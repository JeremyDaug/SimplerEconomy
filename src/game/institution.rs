//! Institutions: organizations that are not strictly profit seeking. V1
//! has one kind, the church of a religion. See `docs/handoff/religion.md`.
//!
//! Every coin an institution takes or gives moves between it and a pop. No
//! institution mints or destroys coin.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::pop::Pop;

/// Coin at or under this many units counts as none, for the gift to the
/// poor in [`Institution::run_day`].
pub const NO_COIN: f64 = 1e-9;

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
    /// Coin per unit of charity. The price is fixed. Finite and `> 0`.
    #[serde(default = "default_one")]
    pub charity_price: f64,
    /// Coin per household a believer keeps before it buys charity. Only
    /// coin above this line is spent on it. Finite and `>= 0`.
    #[serde(default = "default_charity_wealth")]
    pub charity_wealth_per_household: f64,
    /// The religious services good this institution gives away, if any.
    #[serde(default)]
    pub services_good: Option<usize>,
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
    /// Coin given each day to each household of a pop that holds no coin.
    /// Finite and `>= 0`.
    #[serde(default = "default_one")]
    pub poor_gift_per_household: f64,
    /// Coin per believer household the institution keeps in reserve. Above
    /// it, the rest goes out as a festival. Finite and `>= 0`.
    #[serde(default = "default_festival_reserve")]
    pub festival_reserve_per_household: f64,
    /// The research good the institution makes. `None` uses the world's
    /// general research good, see [`Factuals::research_good`].
    #[serde(default)]
    pub research_good: Option<usize>,
    /// Units of research one unit of priest time makes on the side.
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
            services_good: None,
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
    /// Units of research made and given to firms.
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
}

impl Institution {
    /// # New
    ///
    /// An institution with this id, holding nothing.
    pub fn new(id: usize) -> Self {
        Self { id, property: BTreeMap::new(), last_day: InstitutionDay::default() }
    }

    /// # Holding
    ///
    /// Units of `good` held. A good never held is 0. Returns that amount.
    pub fn holding(&self, good: usize) -> f64 {
        self.property.get(&good).copied().unwrap_or(0.0)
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
    /// 5. **Research.** The hired time also makes a little research, given
    ///    equally to every live listed firm that has a research target the
    ///    good suits. With no such firm, none is made.
    /// 6. **The poor.** Each listed pop with no coin is given
    ///    [`InstitutionData::poor_gift_per_household`] per household, from at
    ///    most [`InstitutionData::poor_share`] of the church's coin, scaled
    ///    down together when that is short.
    /// 7. **Festival.** Coin above the reserve per believer household goes
    ///    to the listed pops under the average coin per household, by
    ///    households.
    ///
    /// Coin left after that stays as the church's reserve. Pops and firms
    /// go in ascending id order. `pops` and `firms` hold the actors; only
    /// ids listed on `market` take part. A market with no principal
    /// currency runs nothing. The day is stored on [`Self::last_day`] and
    /// returned.
    pub fn run_day(
        &mut self,
        data: &InstitutionData,
        pops: &mut HashMap<usize, Pop>,
        firms: &mut HashMap<usize, Firm>,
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
            let due = data.tithe_rate * pop.holding(coin);
            let paid = pop.pay_up_to(coin, due);
            self.receive(coin, paid);
            day.tithe += paid;
        }

        // 2. Charity for the wealthy believers.
        if let Some(charity) = data.charity_good {
            for id in &believers {
                let pop = pops.get_mut(id).expect("listed believer");
                let line = data.charity_wealth_per_household * pop.demographics.household.count;
                let spare = pop.holding(coin) - line;
                if spare <= 0.0 {
                    continue;
                }
                let need = (pop.desire_level_for(charity) - pop.holding(charity)).max(0.0);
                let units = need.min(spare / data.charity_price);
                if units <= 0.0 {
                    continue;
                }
                let paid = pop.pay_up_to(coin, units * data.charity_price);
                let bought = paid / data.charity_price;
                self.receive(coin, paid);
                pop.receive_payment(charity, bought);
                day.charity_income += paid;
                day.charity_sold += bought;
            }
        }

        // 3. Priests: the time the services and the bureaucracy need.
        let service_time = if data.services_good.is_some() {
            data.services_per_household * day.believer_households / data.services_per_time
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

        // 4. Services, free to every listed pop.
        if let (Some(services), true) = (data.services_good, need_time > 0.0) {
            let made = hired * (service_time / need_time) * data.services_per_time;
            let households: f64 = listed.iter().map(|id| pops[id].demographics.household.count.max(0.0)).sum();
            if made > 0.0 && households > 0.0 {
                for id in &listed {
                    let pop = pops.get_mut(id).expect("listed pop");
                    let part = made * pop.demographics.household.count.max(0.0) / households;
                    pop.receive_payment(services, part);
                }
                day.services = made;
            }
        }

        // 5. Research for the firms that can use it.
        let research_good = data.research_good.or_else(|| factuals.research_good());
        if let Some(research) = research_good {
            let made = hired * data.research_per_time;
            if made > 0.0 {
                let mut firm_ids: Vec<usize> = market.firms.iter().copied().collect();
                firm_ids.sort_unstable();
                let takers: Vec<usize> = firm_ids
                    .into_iter()
                    .filter(|id| {
                        firms.get(id).is_some_and(|firm| {
                            !firm.is_dead()
                                && firm
                                    .research_targets(factuals, &market.tech)
                                    .iter()
                                    .any(|&tech| factuals.research_suits(research, tech))
                        })
                    })
                    .collect();
                if !takers.is_empty() {
                    let part = made / takers.len() as f64;
                    for id in &takers {
                        firms.get_mut(id).expect("listed taker").receive_good(research, part);
                    }
                    day.research = made;
                }
            }
        }

        // 6. A flat gift to each pop with no coin.
        let poor: Vec<(usize, f64)> = listed
            .iter()
            .map(|id| (*id, &pops[id]))
            .filter(|(_, pop)| pop.demographics.household.count > 0.0 && pop.holding(coin) <= NO_COIN)
            .map(|(id, pop)| (id, data.poor_gift_per_household * pop.demographics.household.count))
            .collect();
        let wanted: f64 = poor.iter().map(|&(_, want)| want).sum();
        let budget = self.holding(coin) * data.poor_share;
        if wanted > 0.0 && budget > 0.0 {
            let scale = (budget / wanted).min(1.0);
            for (id, want) in poor {
                let gift = self.pay_out(coin, want * scale);
                pops.get_mut(&id).expect("listed pop").receive_payment(coin, gift);
                day.poor_gifts += gift;
            }
        }

        // 7. A festival with the coin above the reserve.
        let reserve = data.festival_reserve_per_household * day.believer_households;
        let excess = self.holding(coin) - reserve;
        if excess > 0.0 && day.believer_households > 0.0 {
            let households: f64 = listed.iter().map(|id| pops[id].demographics.household.count.max(0.0)).sum();
            let held: f64 = listed.iter().map(|id| pops[id].holding(coin)).sum();
            if households > 0.0 {
                let average = held / households;
                let under: Vec<(usize, f64)> = listed
                    .iter()
                    .map(|id| (*id, pops[id].demographics.household.count))
                    .filter(|&(id, count)| count > 0.0 && pops[&id].holding(coin) / count < average)
                    .collect();
                let under_households: f64 = under.iter().map(|&(_, count)| count).sum();
                if under_households > 0.0 {
                    for (id, count) in under {
                        let gift = self.pay_out(coin, excess * count / under_households);
                        pops.get_mut(&id).expect("listed pop").receive_payment(coin, gift);
                        day.festival += gift;
                    }
                }
            }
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
    use crate::game::firm::Firm;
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
        let day = church.run_day(&tithe_only(), &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(pops[&1].holding(COIN), 45.0);
        near(pops[&2].holding(COIN), 7.2);
        near(day.tithe, 5.8);
        near(church.holding(COIN), 5.8);
    }

    #[test]
    fn take_the_tithe_from_a_poor_believer_with_no_threshold() {
        // A tenth of a coin per household is well under one coin, and it still pays.
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 1.0)]);
        let market = market(&[1]);
        let mut church = Institution::new(1);
        church.run_day(&tithe_only(), &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(pops[&1].holding(COIN), 0.9);
        near(church.holding(COIN), 0.1);
    }

    #[test]
    fn count_currency_savings_toward_the_tithe() {
        let mut believer = pop(1, FAITH, 10.0, 10.0);
        believer.move_to_savings(COIN, 6.0);
        let mut pops = pops(vec![believer]);
        let market = market(&[1]);
        let mut church = Institution::new(1);
        church.run_day(&tithe_only(), &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(church.holding(COIN), 1.0);
        near(pops[&1].holding(COIN), 9.0);
    }

    #[test]
    fn not_tithe_a_pop_of_another_religion_or_none() {
        let mut pops = pops(vec![pop(1, 0, 10.0, 50.0), pop(2, 2, 10.0, 50.0)]);
        let market = market(&[1, 2]);
        let mut church = Institution::new(1);
        let day = church.run_day(&tithe_only(), &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(day.tithe, 0.0);
        near(pops[&1].holding(COIN), 50.0);
        near(pops[&2].holding(COIN), 50.0);
    }

    #[test]
    fn move_the_tithe_without_making_or_losing_coin() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 50.0), pop(2, FAITH, 3.0, 0.7), pop(3, 0, 4.0, 12.0)]);
        let market = market(&[1, 2, 3]);
        let mut church = Institution::new(1);
        church.receive(COIN, 2.5);
        let before = total_coin(&pops, &church);
        let day = church.run_day(&tithe_only(), &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(total_coin(&pops, &church), before);
        near(church.holding(COIN), 2.5 + day.tithe);
    }

    #[test]
    fn sell_charity_at_its_fixed_price_only_from_coin_above_the_wealth_line() {
        let factuals = Factuals::new().with_religion(Religion::new(FAITH, "faith").with_desire({
            let mut demo = DemoDesire::new(2).with_good(DesireTarget::new(CHARITY, DesireTargetType::Consume, 1.0)).with_amount(2.0);
            demo.tier = 2;
            demo
        }));
        let mut rich = pop(1, 0, 1.0, 100.0);
        rich.set_religion(FAITH, &factuals);
        let mut poor = pop(2, 0, 1.0, 5.0);
        poor.set_religion(FAITH, &factuals);
        let mut pops = pops(vec![rich, poor]);
        let market = market(&[1, 2]);
        let mut data = tithe_only();
        data.tithe_rate = 0.0;
        data.charity_good = Some(CHARITY);
        data.charity_price = 3.0;
        let mut church = Institution::new(1);
        let day = church.run_day(&data, &mut pops, &mut HashMap::new(), &market, &factuals);
        // One level of the desire is 2 units, at 3 coin each.
        near(pops[&1].holding(CHARITY), 2.0);
        near(pops[&1].holding(COIN), 94.0);
        near(pops[&2].holding(CHARITY), 0.0);
        near(pops[&2].holding(COIN), 5.0);
        near(day.charity_income, 6.0);
        near(church.holding(COIN), 6.0);
    }

    #[test]
    fn hire_believer_priests_at_the_price_of_time_and_serve_everyone() {
        let mut believer = pop(1, FAITH, 10.0, 0.0);
        believer.property.insert(TIME, PopPRow::new(100.0));
        let outsider = pop(2, 0, 10.0, 0.0);
        let mut pops = pops(vec![believer, outsider]);
        let mut market = market(&[1, 2]);
        market.time_price = 0.5;
        let mut data = tithe_only();
        data.services_good = Some(SERVICES);
        data.services_per_household = 2.0;
        data.services_per_time = 4.0;
        data.bureaucracy_time_per_household = 0.5;
        let mut church = Institution::new(1);
        church.receive(COIN, 100.0);
        let day = church.run_day(&data, &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        // Services need 10 * 2 / 4 = 5 time, and the bureaucracy 10 * 0.5 = 5.
        near(day.priest_time(), 10.0);
        near(pops[&1].holding(TIME), 90.0);
        near(day.wages, 5.0);
        near(pops[&1].holding(COIN), 5.0);
        near(church.holding(COIN), 95.0);
        // 5 time makes 20 services, split by households.
        near(day.services, 20.0);
        near(pops[&1].holding(SERVICES), 10.0);
        near(pops[&2].holding(SERVICES), 10.0);
    }

    #[test]
    fn hire_only_the_priests_its_coin_can_pay() {
        let mut believer = pop(1, FAITH, 10.0, 0.0);
        believer.property.insert(TIME, PopPRow::new(100.0));
        let mut pops = pops(vec![believer]);
        let mut market = market(&[1]);
        market.time_price = 1.0;
        let mut data = tithe_only();
        data.bureaucracy_time_per_household = 1.0;
        let mut church = Institution::new(1);
        church.receive(COIN, 4.0);
        let day = church.run_day(&data, &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(day.priest_time(), 4.0);
        near(church.holding(COIN), 0.0);
    }

    #[test]
    fn give_a_flat_gift_to_each_pop_with_no_coin() {
        let mut pops = pops(vec![pop(1, 0, 4.0, 0.0), pop(2, FAITH, 2.0, 0.0), pop(3, 0, 5.0, 30.0)]);
        let market = market(&[1, 2, 3]);
        let mut data = tithe_only();
        data.tithe_rate = 0.0;
        data.poor_gift_per_household = 0.5;
        let mut church = Institution::new(1);
        church.receive(COIN, 100.0);
        let day = church.run_day(&data, &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(pops[&1].holding(COIN), 2.0);
        near(pops[&2].holding(COIN), 1.0);
        near(pops[&3].holding(COIN), 30.0);
        near(day.poor_gifts, 3.0);
        near(church.holding(COIN), 97.0);
    }

    #[test]
    fn scale_the_gifts_down_to_its_share_of_coin() {
        let mut pops = pops(vec![pop(1, 0, 10.0, 0.0)]);
        let market = market(&[1]);
        let mut data = tithe_only();
        data.poor_share = 0.5;
        data.poor_gift_per_household = 1.0;
        let mut church = Institution::new(1);
        church.receive(COIN, 4.0);
        church.run_day(&data, &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        near(pops[&1].holding(COIN), 2.0);
        near(church.holding(COIN), 2.0);
    }

    #[test]
    fn throw_a_festival_for_the_pops_under_average_with_coin_above_its_reserve() {
        let mut pops = pops(vec![pop(1, FAITH, 2.0, 2.0), pop(2, 0, 2.0, 40.0), pop(3, 0, 6.0, 6.0)]);
        let market = market(&[1, 2, 3]);
        let mut data = tithe_only();
        data.tithe_rate = 0.0;
        data.festival_reserve_per_household = 5.0;
        let mut church = Institution::new(1);
        church.receive(COIN, 26.0);
        let day = church.run_day(&data, &mut pops, &mut HashMap::new(), &market, &Factuals::new());
        // Reserve is 2 believer households at 5. The 16 above it goes to pops 1 and 3,
        // under the average of 4.8 a household, by households.
        near(day.festival, 16.0);
        near(church.holding(COIN), 10.0);
        near(pops[&1].holding(COIN), 6.0);
        near(pops[&3].holding(COIN), 18.0);
        near(pops[&2].holding(COIN), 40.0);
    }

    #[test]
    fn give_no_research_without_a_firm_to_use_it() {
        let mut believer = pop(1, FAITH, 10.0, 0.0);
        believer.property.insert(TIME, PopPRow::new(100.0));
        let mut pops = pops(vec![believer]);
        let market = market(&[1]);
        let mut firms: HashMap<usize, Firm> = HashMap::new();
        let mut church = Institution::new(1);
        let mut data = tithe_only();
        data.bureaucracy_time_per_household = 1.0;
        data.research_per_time = 0.5;
        data.research_good = Some(107);
        let day = church.run_day(&data, &mut pops, &mut firms, &market, &Factuals::new());
        near(day.research, 0.0);
    }
}

