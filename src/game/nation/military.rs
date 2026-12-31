//! The nation's military: the Military meter and its constants, manpower,
//! soldier pay and upkeep, and standing-army planning.

use crate::game::util::HashMap;

use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::module::{Module, Price, PublicPricing};

use super::Nation;
#[cfg(doc)]
use super::DecreeKind;
use super::constants::{
    DEFAULT_ENFORCEMENT_SHARE, DEFAULT_GEAR_DECAY_RATE, EPS_TIGHT,
    MAX_SUBSIDY_UNITS, MILITARY_REFORM_READINESS, MIN_NET_COST_SHARE,
    MIN_QUOTE_PRICE, UNPRICED_RESALE_SHARE,
};
use crate::game::good::GoodTag;

/// # Nation
///
/// A Nation is the interface for players in the game. It is also the
/// government: an involuntary organization that can tax and spend.
///
/// V1 has one market and one nation. The ruler is a fixed pop (king and
/// court) that receives a share of collected taxes and does not migrate
/// on its own.
///
/// Legitimacy is soft compliance (people pay and obey willingly).
/// Authority is hard compliance (they obey even when unhappy).
/// Both are meters in `0..=1` the government uses; they are not player resources.
/// Military meter and equipment.
///
/// Size is an absolute measuring stick, not a percent. Manpower defaults
/// to adult males. Manpower is the baseline force and armor (1 each per
/// man); one weapon and one armor per man multiply it. Training and morale
/// are noted for later.
#[derive(Debug, Clone)]
pub struct Military {
    /// Standing size (hired + drafted). Absolute count.
    pub size: f64,
    /// Target standing army size in households set by the government's budget.
    pub target_size: f64,
    /// Hired soldiers (paid).
    pub hired: f64,
    /// Drafted soldiers (no pay, basics covered).
    pub drafted: f64,
    /// Rolling force: 1 per man, times [`BLADE_MULTIPLIER`] for each armed man.
    pub force: f64,
    /// Rolling armor: 1 per man, times [`ARMOR_MULTIPLIER`] for each armored man.
    pub armor: f64,
    /// Offensive efficiency modifier on size. 1.0 = neutral.
    pub offense: f64,
    /// Defensive efficiency modifier on size. 1.0 = neutral.
    pub defense: f64,
    /// Training multiplier. Noted; not applied yet.
    pub training: f64,
    /// Morale buffer. Noted; not applied yet. Can overfill.
    pub morale: f64,
    /// True when a draft is active.
    pub drafting: bool,
    /// Share of soldier time assigned to policing/enforcement (`0.0..=1.0`).
    /// The remaining `1.0 - enforcement_share` is military/combat manpower.
    pub enforcement_share: f64,
}

impl Default for Military {
    fn default() -> Self {
        Self {
            size: 0.0,
            target_size: 0.0,
            hired: 0.0,
            drafted: 0.0,
            force: 0.0,
            armor: 0.0,
            offense: 1.0,
            defense: 1.0,
            training: 1.0,
            morale: 1.0,
            drafting: false,
            enforcement_share: DEFAULT_ENFORCEMENT_SHARE,
        }
    }
}

/// Daily rate [`Military::force`] and [`Military::armor`] close on their
/// stabilized targets (an exponential moving average, about a ten day span).
pub const MILITARY_RATING_RATE: f64 = 0.1;

/// Rating of one blade (good 17). A man carrying one has [`BLADE_MULTIPLIER`]
/// times the force of an unarmed man.
pub const BLADE_FORCE: f64 = 1.0;

/// Rating of one set of armor (good 116). A man wearing one has
/// [`ARMOR_MULTIPLIER`] times the armor of an unarmored man.
pub const ARMOR_RATING: f64 = 1.0;

/// Force multiplier of an armed man: `1.0 + BLADE_FORCE` = 2.0.
pub const BLADE_MULTIPLIER: f64 = 1.0 + BLADE_FORCE;

/// Armor multiplier of an armored man: `1.0 + ARMOR_RATING` = 2.0.
pub const ARMOR_MULTIPLIER: f64 = 1.0 + ARMOR_RATING;

impl Military {
    /// Maximum daily step in [`Self::enforcement_share`] (2% per day).
    pub const MAX_ENFORCEMENT_STEP: f64 = 0.02;

    /// Share of soldier time dedicated to military/combat duty (`1.0 - enforcement_share`).
    pub fn military_share(&self) -> f64 {
        (1.0 - self.enforcement_share.clamp(0.0, 1.0)).clamp(0.0, 1.0)
    }

    /// Effective combat manpower after subtracting time allocated to enforcement.
    pub fn effective_size(&self) -> f64 {
        (self.size * self.military_share()).max(0.0)
    }

    /// Offensive power: effective_size × force-per-man × offense. Zero with no combat men.
    pub fn offensive_power(&self) -> f64 {
        let eff = self.effective_size();
        if eff <= 0.0 {
            return 0.0;
        }
        let per = self.force.max(0.0) / eff;
        eff * per.max(1.0) * self.offense
    }

    /// Defensive power: effective_size × armor-per-man × defense. Zero with no combat men.
    pub fn defensive_power(&self) -> f64 {
        let eff = self.effective_size();
        if eff <= 0.0 {
            return 0.0;
        }
        let per = self.armor.max(0.0) / eff;
        eff * per.max(1.0) * self.defense
    }

    /// The `(force, armor)` this army settles at with its effective combat
    /// manpower (`size * military_share()`) and gear.
    ///
    /// Spare blades or armor beyond one per effective man add nothing. No combat
    /// men (`effective_size() <= 0`) is 0.
    pub fn stabilized_ratings(&self, blades: f64, armor: f64) -> (f64, f64) {
        let eff = self.effective_size();
        if eff <= 0.0 {
            return (0.0, 0.0);
        }
        let armed = blades.max(0.0).min(eff);
        let armored = armor.max(0.0).min(eff);
        let force = (eff - armed) + armed * BLADE_MULTIPLIER;
        let armor = (eff - armored) + armored * ARMOR_MULTIPLIER;
        (force, armor)
    }

    /// Moves [`Self::force`] and [`Self::armor`] one day toward
    /// [`Self::stabilized_ratings`], up or down, as a rolling average.
    ///
    /// With no effective combat men (`effective_size() <= 0`) both are exactly 0,
    /// so an empty or 100%-policing army has no combat force, offence, or defence.
    pub fn roll_ratings(&mut self, blades: f64, armor: f64) {
        self.roll_ratings_scaled(blades, armor, 1.0);
    }

    /// Like [`Self::roll_ratings`], scaling stabilized readiness targets by
    /// `readiness_scale` (e.g. `1.15` during a [`DecreeKind::MilitaryReform`]).
    pub fn roll_ratings_scaled(&mut self, blades: f64, armor: f64, readiness_scale: f64) {
        let eff = self.effective_size();
        if eff <= 0.0 {
            self.force = 0.0;
            self.armor = 0.0;
            return;
        }
        let scale = readiness_scale.max(0.0);
        let (force, armor) = self.stabilized_ratings(blades, armor);
        self.force += MILITARY_RATING_RATE * (force * scale - self.force);
        self.armor += MILITARY_RATING_RATE * (armor * scale - self.armor);
        if self.force < EPS_TIGHT {
            self.force = 0.0;
        }
        if self.armor < EPS_TIGHT {
            self.armor = 0.0;
        }
    }
}

impl Nation {
    /// # Manpower
    ///
    /// Adult males available. Default law: only adult males count.
    /// `adult * (1 - adult_mf) * household.count`, summed across pops.
    pub fn manpower(&self, actors: &crate::game::actors::Actors) -> f64 {
        actors.pops.values().map(|pop| {
            let h = &pop.demographics.household;
            h.adult * (1.0 - h.adult_mf) * h.count.max(0.0)
        }).sum()
    }

    /// # Hire Soldiers
    ///
    /// Adds up to `count` hired soldiers, capped by remaining manpower.
    pub fn hire_soldiers(&mut self, actors: &crate::game::actors::Actors, count: f64) {
        let available = (self.manpower(actors) - self.military.size).max(0.0);
        let add = count.min(available).max(0.0);
        self.military.hired += add;
        self.military.size += add;
    }

    /// # Draft
    ///
    /// Forces up to `count` adult males into service. No pay.
    /// Sets the drafting flag.
    pub fn draft(&mut self, actors: &crate::game::actors::Actors, count: f64) {
        let available = (self.manpower(actors) - self.military.size).max(0.0);
        let add = count.min(available).max(0.0);
        self.military.drafted += add;
        self.military.size += add;
        self.military.drafting = true;
    }

    /// # Update Military Ratings
    ///
    /// Rolls [`Military::force`] and [`Military::armor`] one day toward what
    /// the army's current men (`military.size`) and the blades (17) and armor
    /// (116) the nation holds support. Buying gear never
    /// adds rating directly; it only raises the target, and gear that decays
    /// or leaves lowers it. See [`Military::roll_ratings`].
    /// Effective combat manpower, including any active [`DecreeKind::MilitaryReform`]
    /// readiness bonus (+15%).
    pub fn effective_military_size(&self) -> f64 {
        let mult = if self.has_military_reform() { MILITARY_REFORM_READINESS } else { 1.0 };
        self.military.effective_size() * mult
    }

    /// Rolls force and armor toward what the held gear supports.
    ///
    /// Force is the total holdings of goods tagged [`GoodTag::Weapon`].
    /// Armor is the total holdings of goods tagged [`GoodTag::Armor`].
    /// The good ids do not matter; only the tags do.
    pub fn update_military_ratings(&mut self, factuals: &Factuals) {
        let blades = self.holding_of_tag(factuals, GoodTag::Weapon);
        let armor = self.holding_of_tag(factuals, GoodTag::Armor);
        let scale = if self.has_military_reform() { MILITARY_REFORM_READINESS } else { 1.0 };
        self.military.roll_ratings_scaled(blades, armor, scale);
    }

    /// Total quantity this nation holds of goods carrying `tag`.
    fn holding_of_tag(&self, factuals: &Factuals, tag: GoodTag) -> f64 {
        factuals.goods_with_tag(tag).iter().map(|&id| self.holding(id)).sum()
    }

    /// # Pay Soldiers
    ///
    /// Hired soldiers get a wage. Conscripts get no pay; their basics
    /// are covered by the supplies the nation already bought.
    /// Wage is a flat coin amount per hired soldier pop.
    /// Pays in ascending pop id order and returns total coin paid.
    pub fn pay_soldiers(
        &mut self,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
        coin: usize,
        wage: f64,
    ) -> f64 {
        self.pay_soldiers_bounded(pops, coin, wage, false).0
    }

    /// Pays hired `PopRole::Soldier` pops `households * wage_per_household` in
    /// ascending pop id order, optionally printing debt up to `debt_cap()`.
    /// Returns `(total_paid, coin_minted)`.
    pub fn pay_soldiers_bounded(
        &mut self,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
        coin: usize,
        wage_per_household: f64,
        allow_debt: bool,
    ) -> (f64, f64) {
        let mut no_firms = HashMap::default();
        let (paid, out) = self.pay_soldiers_financed(pops, &mut no_firms, coin, wage_per_household, allow_debt);
        (paid, out.total())
    }

    /// Pays hired soldiers, financing any treasury shortfall via unified lender
    /// selection (cheaper of domestic bank bonds vs dynamic foreign debt, then
    /// the other, then last-resort printed debt).
    pub fn pay_soldiers_financed(
        &mut self,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
        firms: &mut HashMap<usize, crate::game::firm::Firm>,
        coin: usize,
        wage_per_household: f64,
        allow_debt: bool,
    ) -> (f64, super::BorrowOutcome) {
        if wage_per_household <= 0.0 {
            return (0.0, super::BorrowOutcome::default());
        }
        let mut ids: Vec<usize> = pops.keys().copied().collect();
        ids.sort_unstable();
        let mut total_paid = 0.0;
        let mut borrowed = super::BorrowOutcome::default();
        for id in ids {
            let Some(pop) = pops.get_mut(&id) else { continue; };
            match pop.role {
                crate::game::pop::PopRole::Soldier => {
                    let due = pop.demographics.household.count.max(1.0) * wage_per_household;
                    let have = self.holding(coin);
                    if due > have && allow_debt {
                        borrowed.add(self.borrow_shortfall_capped_map(coin, due - have, firms));
                    }
                    let paid = self.pay_out(coin, due);
                    if paid > 0.0 {
                        pop.receive_payment(coin, paid);
                        self.last_day.wages_paid += paid;
                        total_paid += paid;
                    }
                }
                crate::game::pop::PopRole::Conscript => {
                    // Basics covered by supplies already purchased. No pay.
                }
                _ => {}
            }
        }
        (total_paid, borrowed)
    }

    /// Smallest wage per soldier household, for markets that price basic
    /// needs at or near 0.
    pub const MIN_SOLDIER_WAGE: f64 = 0.5;

    /// Daily replenishment cost of one soldier household's gear: blades (17),
    /// armor (116), and supplies (117) at their decay rate and market price.
    pub fn soldier_gear_upkeep(&self, market: &Market, factuals: &Factuals) -> f64 {
        let mut gear = 0.0;
        for tag in [GoodTag::Weapon, GoodTag::Armor, GoodTag::MilitarySupply] {
            let goods = factuals.goods_with_tag(tag);
            if goods.is_empty() { continue; }
            // Average decay*price across goods of this role, so one weapon
            // and three cost the same per soldier as one of the middle.
            let mut sum = 0.0;
            for good in &goods {
                let decay = factuals.goods.get(good).map(|g| g.decay_rate).unwrap_or(DEFAULT_GEAR_DECAY_RATE);
                let price = market.price(*good).max(MIN_QUOTE_PRICE);
                sum += decay * price;
            }
            gear += sum / goods.len() as f64;
        }
        gear
    }

    /// Estimated daily upkeep per soldier household: wage plus gear
    /// replenishment. `basic_needs` is one day of basic needs **per
    /// household** (see `Pop::household_day_savings`), not per pop.
    pub fn soldier_upkeep(&self, market: &Market, factuals: &Factuals, basic_needs: f64) -> f64 {
        let wage = basic_needs.max(Self::MIN_SOLDIER_WAGE);
        (wage + self.soldier_gear_upkeep(market, factuals)).max(Self::MIN_SOLDIER_WAGE)
    }

    /// Sizes the standing army as `(wage_per_household, target_households)`.
    ///
    /// `basic_needs` and `common_needs` are one day of that tier **per
    /// household**; `gear` is [`Self::soldier_gear_upkeep`]; `budget` is the
    /// day's military budget; `cap` is the most households the manpower
    /// allows.
    ///
    /// The wage always covers basic needs. The budget first buys households
    /// at that wage, up to `cap`. Only once `cap` is affordable does spare
    /// budget lift the wage, by at most `common_needs`, so soldiers also get
    /// common needs when the government can afford it.
    pub fn plan_standing_army(
        basic_needs: f64,
        common_needs: f64,
        gear: f64,
        budget: f64,
        cap: f64,
    ) -> (f64, f64) {
        let basic = basic_needs.max(Self::MIN_SOLDIER_WAGE);
        let gear = gear.max(0.0);
        let cap = cap.max(0.0).floor();
        if budget <= 0.0 || cap < 1.0 {
            return (basic, 0.0);
        }
        let affordable = (budget / (basic + gear)).floor();
        if affordable < cap {
            return (basic, affordable.max(0.0));
        }
        let spare = budget / cap - basic - gear;
        (basic + spare.clamp(0.0, common_needs.max(0.0)), cap)
    }

    /// Dynamically sizes `target_units` on buy-and-resell `PublicProvision`
    /// modules (`owned_firm: None`) from `subsidy_budget`.
    pub fn size_subsidies(&mut self, market: &Market, subsidy_budget: f64) {
        let count = self
            .modules
            .iter()
            .filter(|m| matches!(m, Module::PublicProvision { owned_firm: None, .. }))
            .count();
        if count == 0 {
            return;
        }
        let per_mod = (subsidy_budget / count as f64).max(0.0);
        for m in &mut self.modules {
            if let Module::PublicProvision {
                good,
                target_units,
                pricing,
                owned_firm: None,
                ..
            } = m
            {
                let mp = market.price(*good).max(MIN_QUOTE_PRICE);
                let resale = match pricing {
                    PublicPricing::Competitive => mp,
                    PublicPricing::Margin(margin) => (mp * (1.0 + *margin)).max(MIN_QUOTE_PRICE),
                    PublicPricing::Fixed(price) => match price {
                        Price::Static(v) => (*v).max(MIN_QUOTE_PRICE),
                        _ => mp * UNPRICED_RESALE_SHARE,
                    },
                    PublicPricing::Free => 0.0,
                };
                let net_cost = (mp - resale).max(mp * MIN_NET_COST_SHARE).max(MIN_QUOTE_PRICE);
                *target_units = (per_mod / net_cost).clamp(0.0, MAX_SUBSIDY_UNITS);
            }
        }
    }
}
