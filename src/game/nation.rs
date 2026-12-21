use std::collections::{BTreeMap, HashMap};

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::module::{AppliesTo, Module, Price, PublicPricing, TaxKind};
use crate::game::personality::Personality;
use crate::game::pop::SellOffer;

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
            enforcement_share: 0.50,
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
        if self.force < 1e-12 {
            self.force = 0.0;
        }
        if self.armor < 1e-12 {
            self.armor = 0.0;
        }
    }
}

/// One day's income and expenses for a nation.
#[derive(Debug, Clone, Default)]
pub struct NationDay {
    /// Tax coin collected.
    pub tax_collected: f64,
    /// Interest accrued on debt.
    pub interest_paid: f64,
    /// Wages to agents, soldiers, and politicos.
    pub wages_paid: f64,
    /// Firm losses covered.
    pub losses_covered: f64,
    /// Coin spent buying admin and military goods.
    pub goods_bought: f64,
    /// Coin removed from treasury to repay debt principal and interest.
    pub debt_paid: f64,
    /// Remainder surplus dividend paid to the ruler pop.
    pub ruler_dividend: f64,
    /// Tariff coin collected at the border today, see [`Nation::receive_tariff`].
    /// It is already in the treasury, and it counts toward `tax_collected`.
    pub tariff_collected: f64,
    /// Subvention coin paid to traders at the border today, see
    /// [`Nation::pay_subvention`]. It left the treasury and counts in [`Self::expenses`].
    pub subvention_paid: f64,
}

impl NationDay {
    pub fn income(&self) -> f64 { self.tax_collected }
    pub fn expenses(&self) -> f64 {
        self.interest_paid
            + self.wages_paid
            + self.losses_covered
            + self.goods_bought
            + self.debt_paid
            + self.ruler_dividend
            + self.subvention_paid
    }
}

/// Per-module daily accounting, rolling EMAs, and priority allocation state.
///
/// Kept in lockstep with [`Nation::modules`] via [`Nation::ensure_module_stats`],
/// [`Nation::push_module`], and [`Nation::remove_module`].
#[derive(Debug, Clone)]
pub struct ModuleStats {
    /// Coin revenue attributed to this module today.
    pub today_revenue: f64,
    /// Imputed admin cost plus direct spending/loss coverage for this module today.
    pub today_cost: f64,
    /// Exponential moving average of daily revenue.
    pub revenue_ema: f64,
    /// Exponential moving average of daily cost.
    pub cost_ema: f64,
    /// Share of this module's bureaucracy/enforcement need funded today (`0.0..=1.0`).
    pub effectiveness: f64,
    /// Number of days this module has been active.
    pub days_active: u64,
    /// Zero-based priority rank assigned during admin allocation (`0` = highest).
    pub priority_rank: usize,
}

impl Default for ModuleStats {
    fn default() -> Self {
        Self {
            today_revenue: 0.0,
            today_cost: 0.0,
            revenue_ema: 0.0,
            cost_ema: 0.0,
            effectiveness: 1.0,
            days_active: 0,
            priority_rank: 0,
        }
    }
}

impl ModuleStats {
    /// Rolling net daily return (`revenue_ema - cost_ema`).
    pub fn net_ema(&self) -> f64 {
        self.revenue_ema - self.cost_ema
    }

    /// Rolling net return per unit of administrative weight.
    pub fn efficiency(&self, admin_weight: f64) -> f64 {
        self.net_ema() / admin_weight.max(0.1)
    }
}

/// Kind of legislative action recorded in [`Nation::law_history`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LawAction {
    Implemented,
    Modified,
    Repealed,
    Defaulted,
    Decreed,
}

impl LawAction {
    /// Short display label for UI and logs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Implemented => "Implemented",
            Self::Modified => "Modified",
            Self::Repealed => "Repealed",
            Self::Defaulted => "Defaulted",
            Self::Decreed => "Decreed",
        }
    }
}

/// Instant or short-duration temporary decrees a government can issue as a
/// tactical tool or holding-pattern buffer between structural law changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecreeKind {
    /// Short-duration temporary surcharge on household coin reserves.
    SpecialTax { rate: f64 },
    /// One-shot payout of a slice of surplus treasury reserves to households.
    GoodwillDisbursement,
    /// Temporary administrative reform reducing bureaucracy needs and boosting
    /// admin effectiveness.
    BureaucracyReform,
    /// Temporary military reform boosting effective readiness and easing
    /// enforcement pressure.
    MilitaryReform,
}

impl DecreeKind {
    /// Stable anti-spam lockout key for this decree kind.
    pub fn lockout_key(self) -> &'static str {
        match self {
            Self::SpecialTax { .. } => "SpecialTax",
            Self::GoodwillDisbursement => "GoodwillDisbursement",
            Self::BureaucracyReform => "BureaucracyReform",
            Self::MilitaryReform => "MilitaryReform",
        }
    }

    /// Human-readable summary for [`Nation::law_history`].
    pub fn label(self) -> String {
        match self {
            Self::SpecialTax { rate } => format!("Special Tax ({:.0}%)", rate * 100.0),
            Self::GoodwillDisbursement => "Goodwill Disbursement".to_string(),
            Self::BureaucracyReform => "Bureaucracy Reform".to_string(),
            Self::MilitaryReform => "Military Reform".to_string(),
        }
    }
}

/// An active temporary decree currently in effect on a [`Nation`].
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveDecree {
    pub kind: DecreeKind,
    pub enacted_day: u64,
    pub days_remaining: u64,
}

/// Permanent record of a single law change on a [`Nation`].
#[derive(Debug, Clone)]
pub struct LawChange {
    pub day: u64,
    pub action: LawAction,
    pub summary: String,
    pub authority_cost: f64,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct Nation {
    pub id: usize,
    pub name: String,
    /// Coin and other goods held by the nation.
    pub property: BTreeMap<usize, f64>,
    /// Pluggable law and function modules (taxes, bans, etc.).
    pub modules: Vec<Module>,
    /// Pop id of the ruler (king + court). None until seeded.
    pub ruler: Option<usize>,
    /// Share of collected tax given to the ruler pop each day. `0..=1`.
    pub ruler_share: f64,
    /// Soft power. High improves tax compliance and lowers the cost of policy changes.
    /// Low raises dodge and unrest. `0..=1`.
    pub legitimacy: f64,
    /// Hard power. High suppresses unrest and improves collection/enforcement.
    /// `0..=1`.
    pub authority: f64,
    /// Outstanding debt (coin the nation has printed and not repaid).
    pub debt: f64,
    /// Daily interest rate. 5% per 50 days ≈ 0.001 per day.
    pub interest_rate: f64,
    /// True when debt > GDP. Either crisis flag triggers Budgetary Crisis; both trigger Full Default.
    pub debt_crisis: bool,
    /// True when interest due > tax revenue. Either crisis flag triggers Budgetary Crisis; both trigger Full Default.
    pub interest_crisis: bool,
    /// Consecutive days spent in Full Default (`debt_crisis && interest_crisis`).
    /// Resets to `0` as soon as the nation exits Full Default.
    pub full_default_days: u64,
    /// Total number of completed total defaults (regime collapses) this nation has suffered.
    pub default_count: u64,
    /// Extra enforcement consumed this day by forced actions.
    /// Cleared after the authority update. Taxes and laws add their
    /// own cost through [`Self::authority_target`].
    pub enforcement_pressure: f64,
    /// Temporary legitimacy push (festivals, victories). Added to the
    /// mood target for one drift, then cleared.
    pub legitimacy_push: f64,
    /// Temporary authority push. Added to the enforcement target.
    pub authority_push: f64,
    /// Share of tax and ban that slips to a black market. 0 = none.
    /// Hook only; no sales path yet.
    pub black_market: f64,
    /// Institutions joined to this nation.
    pub institutions: Vec<usize>,
    /// Government personality (aggression, novelty, centralization, intervention).
    pub personality: Personality,
    /// Rolling 20-day exponential moving average of daily tax revenue.
    pub revenue_ema: f64,
    /// Spending throttle in `0.0..=1.0` (`1.0` = full spending, `0.0` = debt cap reached).
    pub debt_brake: f64,
    /// Military meter, manpower, and equipment.
    pub military: Military,
    /// Last day's budget.
    pub last_day: NationDay,
    /// The nation's own bid per good for its market buys (military gear,
    /// admin goods, buy-and-resell provision), as an absolute unit price.
    ///
    /// Seeded from the market price on first use, raised like any other
    /// buyer's bid on a day the buy went unmet or was priced out, and pulled
    /// back toward the market price by `deal.quote_pull_strength`.
    pub buy_bids: BTreeMap<usize, f64>,
    /// Per-module accounting and admin allocation state, aligned with [`Self::modules`].
    pub module_stats: Vec<ModuleStats>,
    /// Full unbounded history of law implementations, modifications, and repeals.
    pub law_history: Vec<LawChange>,
    /// Earliest turn on which [`Self::review_laws`] may act next.
    pub next_law_review_day: u64,
    /// De facto internal state bureaucracy firm running `make bureaucracy` (good 111).
    ///
    /// Kept internal so private firms do not spawn for non-industrial admin processes.
    /// TODO(future): Bureaucracy can later be promoted to its own `Institution`
    /// or privatized / offloaded to private firms via law.
    pub bureaucracy_firm: Option<usize>,
    /// Per-law soft lockout schedule: maps `Module::lockout_key()` to the earliest
    /// day that law may be re-enacted or repealed (except net-loss repeals in crisis).
    pub law_lockouts: BTreeMap<String, u64>,
    /// Currently active temporary decrees.
    pub active_decrees: Vec<ActiveDecree>,
    /// Per-decree anti-spam lockout schedule: maps `DecreeKind::lockout_key()`
    /// to the earliest day that decree may be issued again.
    pub decree_lockouts: BTreeMap<String, u64>,
    /// Transient per-actor tax assessment breakdown by module index, cleared in [`Self::collect_taxes`].
    pending_by_module: HashMap<Actor, Vec<(usize, f64)>>,
}

impl Nation {
    /// # New
    ///
    /// A nation with this id and name, holding nothing.
    /// Starts at moderate legitimacy and lower authority.
    pub fn new(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            property: BTreeMap::new(),
            modules: Vec::new(),
            ruler: None,
            ruler_share: 0.1,
            legitimacy: 0.5,
            authority: 0.5,
            debt: 0.0,
            interest_rate: 0.05 / 50.0,
            debt_crisis: false,
            interest_crisis: false,
            full_default_days: 0,
            default_count: 0,
            enforcement_pressure: 0.0,
            legitimacy_push: 0.0,
            authority_push: 0.0,
            black_market: 0.0,
            institutions: Vec::new(),
            personality: Personality::default(),
            revenue_ema: 0.0,
            debt_brake: 1.0,
            military: Military::default(),
            last_day: NationDay::default(),
            buy_bids: BTreeMap::new(),
            module_stats: Vec::new(),
            law_history: Vec::new(),
            next_law_review_day: 30,
            bureaucracy_firm: None,
            law_lockouts: BTreeMap::new(),
            active_decrees: Vec::new(),
            decree_lockouts: BTreeMap::new(),
            pending_by_module: HashMap::new(),
        }
    }

    /// # Holding
    ///
    /// Units of `good` held. A good never held is 0.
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
    /// Removes up to `units` of `good`. Returns the units removed.
    pub fn pay_out(&mut self, good: usize, units: f64) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        let Some(held) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let take = units.min(*held).max(0.0);
        *held -= take;
        take
    }

    /// # Decay Goods
    ///
    /// Decays every good held by this nation according to its `decay_rate`
    /// in `factuals`. Returns the amount decayed per good so currency decay
    /// can be recorded on the coin ledger.
    pub fn decay_goods(&mut self, factuals: &Factuals) -> HashMap<usize, f64> {
        let mut decayed = HashMap::new();
        for (&good, qty) in &mut self.property {
            if *qty <= 0.0 {
                continue;
            }
            let rate = factuals
                .goods
                .get(&good)
                .map(|g| g.decay_rate.clamp(0.0, 1.0))
                .unwrap_or(0.0);
            if rate > 0.0 {
                let lost = *qty * rate;
                *qty = (*qty - lost).max(0.0);
                if lost > 0.0 {
                    decayed.insert(good, lost);
                }
            }
        }
        self.property.retain(|_, qty| *qty > 1e-12);
        decayed
    }

    /// # Legitimacy Target
    ///
    /// Household-weighted mood target.
    ///
    /// Content (no happiness, no anger) sits at 0.75. Happiness pushes
    /// toward 1.0. Anger pulls down. Fear and hope are ignored for now.
    /// Empty population returns 0.75.
    pub fn legitimacy_target(&self, actors: &crate::game::actors::Actors) -> f64 {
        let mut weight = 0.0;
        let mut sum = 0.0;
        for pop in actors.pops.values() {
            let h = pop.demographics.household.count.max(0.0);
            if h <= 0.0 { continue; }
            let happy = pop.sentiment.happiness();
            let angry = pop.sentiment.anger();
            // Content baseline 0.75, happiness adds up to 0.25, anger
            // subtracts up to 0.5.
            let score = (0.75 + 0.25 * happy - 0.5 * angry).clamp(0.0, 1.0);
            sum += score * h;
            weight += h;
        }
        if weight <= 0.0 { 0.75 } else { sum / weight }
    }

    /// # Authority Target
    ///
    /// Enforcement held (good 112) relative to enforcement need.
    ///
    /// Need is the enforcement from [`Self::bureaucracy_needs`] plus any
    /// temporary pressure. Holding at least `need` enforcement gives a
    /// target of 1.0; holding less pulls authority down proportionally.
    /// When `need <= 0`, returns 1.0. Drifts; does not snap.
    pub fn authority_target(&self, households: f64) -> f64 {
        let held = self.holding(112).max(0.0);
        let (_, enforcement_need) = self.bureaucracy_needs(households);
        let need = enforcement_need + self.enforcement_pressure;
        if need <= 0.0 {
            return 1.0;
        }
        (held / need).clamp(0.0, 1.0)
    }

    /// # Drift Authority
    ///
    /// Moves authority 10% of the way toward `target`.
    pub fn drift_authority(&mut self, target: f64) {
        let target = target.clamp(0.0, 1.0);
        let target = (target + self.authority_push).clamp(0.0, 1.0);
        self.authority += (target - self.authority) * 0.1;
        self.enforcement_pressure = 0.0;
        self.authority_push = 0.0;
    }

    /// # Drift Legitimacy
    ///
    /// Moves legitimacy 10% of the way toward `target`.
    ///
    /// `target` is clamped to `0..=1`. Later this target will come from
    /// average common-desire satisfaction, tax burden, and other factors.
    /// Authority is left for modules and military meter to raise.
    pub fn drift_legitimacy(&mut self, target: f64) {
        let target = target.clamp(0.0, 1.0);
        let target = (target + self.legitimacy_push).clamp(0.0, 1.0);
        self.legitimacy_push = 0.0;
        self.legitimacy += 0.1 * (target - self.legitimacy);
        self.legitimacy = self.legitimacy.clamp(0.0, 1.0);
    }

    /// # Tariff Rates
    ///
    /// The shares of external value the border takes on `good`, as
    /// `(import, export)`.
    ///
    /// Each [`Module::Tariff`] that covers `good` (its own good, or every
    /// tradeable good) adds its rate, scaled by the module's administrative
    /// effectiveness, to the directions it hits. A module below 25%
    /// effectiveness collects nothing, as a ban or charter does. `categories`
    /// is unused for now and kept for category targets. Each direction is held
    /// to 0.9. Returns the two shares.
    pub fn tariff_rates(&self, good: usize, categories: &[String]) -> (f64, f64) {
        let _ = categories;
        let mut import = 0.0;
        let mut export = 0.0;
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.tariff() else {
                continue;
            };
            if target.is_some_and(|g| g != good) {
                continue;
            }
            let eff = self.module_effectiveness(idx);
            if eff < 0.25 || rate <= 0.0 {
                continue;
            }
            if imports {
                import += rate * eff;
            }
            if exports {
                export += rate * eff;
            }
        }
        (import.min(0.9), export.min(0.9))
    }

    /// # Receive Tariff
    ///
    /// Takes `amount` coin of tariff paid on `good` into the treasury.
    ///
    /// The coin is added to the treasury and to
    /// [`NationDay::tariff_collected`]. Revenue is split over the tariff
    /// modules that cover the good and the direction, by their effective
    /// rates, onto each module's `today_revenue`, so the nation's EMAs and
    /// admin allocation see what a tariff earns. Nothing is done for an
    /// amount that is not above 0.
    pub fn receive_tariff(&mut self, coin: usize, good: usize, categories: &[String], import: bool, amount: f64) {
        let _ = categories;
        if !(amount > 0.0) {
            return;
        }
        self.ensure_module_stats();
        self.receive(coin, amount);
        self.last_day.tariff_collected += amount;
        let mut shares: Vec<(usize, f64)> = Vec::new();
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.tariff() else {
                continue;
            };
            if target.is_some_and(|g| g != good) || !(if import { imports } else { exports }) {
                continue;
            }
            let weight = rate * self.module_effectiveness(idx);
            if weight > 0.0 {
                shares.push((idx, weight));
            }
        }
        let total: f64 = shares.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for (idx, weight) in shares {
                self.module_stats[idx].today_revenue += amount * weight / total;
            }
        }
    }

    /// # Subvention Rates
    ///
    /// The shares of external value the treasury pays on `good`, as
    /// `(import, export)`: the mirror of [`Self::tariff_rates`].
    ///
    /// Each [`Module::Subvention`] that covers `good` adds its rate, scaled by the
    /// module's administrative effectiveness, to the directions it pays. A
    /// module below 25% effectiveness pays nothing. Each direction is held to
    /// 0.9, so a landed cost can never go below a tenth of the external price.
    pub fn subvention_rates(&self, good: usize, categories: &[String]) -> (f64, f64) {
        let _ = categories;
        let mut import = 0.0;
        let mut export = 0.0;
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.subvention() else {
                continue;
            };
            if target.is_some_and(|g| g != good) {
                continue;
            }
            let eff = self.module_effectiveness(idx);
            if eff < 0.25 || rate <= 0.0 {
                continue;
            }
            if imports {
                import += rate * eff;
            }
            if exports {
                export += rate * eff;
            }
        }
        (import.min(0.9), export.min(0.9))
    }

    /// # Pay Subvention
    ///
    /// Pays up to `amount` coin of subvention on `good` out of the treasury.
    ///
    /// Only the coin the treasury holds is paid: nothing is printed and the
    /// treasury never goes below 0. The coin leaves the treasury, goes onto
    /// [`NationDay::subvention_paid`], and is charged to the subvention modules that
    /// cover the good and the direction, split by their effective rates, onto
    /// each module's `today_cost`. Returns the coin paid, which the caller hands
    /// to the trader.
    pub fn pay_subvention(&mut self, coin: usize, good: usize, categories: &[String], import: bool, amount: f64) -> f64 {
        let _ = categories;
        if !(amount > 0.0) {
            return 0.0;
        }
        self.ensure_module_stats();
        let paid = self.pay_out(coin, amount);
        if !(paid > 0.0) {
            return 0.0;
        }
        self.last_day.subvention_paid += paid;
        let mut shares: Vec<(usize, f64)> = Vec::new();
        for (idx, module) in self.modules.iter().enumerate() {
            let Some((target, rate, imports, exports)) = module.subvention() else {
                continue;
            };
            if target.is_some_and(|g| g != good) || !(if import { imports } else { exports }) {
                continue;
            }
            let weight = rate * self.module_effectiveness(idx);
            if weight > 0.0 {
                shares.push((idx, weight));
            }
        }
        let total: f64 = shares.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for (idx, weight) in shares {
                self.module_stats[idx].today_cost += paid * weight / total;
            }
        }
        paid
    }

    /// # May Sell
    ///
    /// Whether `seller` is allowed to sell `good`.
    ///
    /// True if no charter or monopoly covers the good, or if the seller
    /// holds the charter / is the monopoly holder. False otherwise.
    pub fn may_sell(&self, seller: crate::game::actor::Actor, good: usize, categories: &[String]) -> bool {
        for (idx, module) in self.modules.iter().enumerate() {
            if self.module_effectiveness(idx) < 0.25 {
                continue;
            }
            if let Some((target, holders)) = module.charter() {
                if target.matches(good, categories) && !holders.contains(&seller) {
                    return false;
                }
            }
            if let Some((target, holder)) = module.monopoly_charter() {
                if target.matches(good, categories) && holder != seller {
                    return false;
                }
            }
        }
        true
    }

    /// # Is Chartered
    ///
    /// Whether any Charter or MonopolyCharter module on this nation covers
    /// `good` with the given categories. Used when evaluating whether an
    /// unchartered new firm may be founded for that good.
    pub fn is_chartered(&self, good: usize, categories: &[String]) -> bool {
        self.modules.iter().any(|module| {
            module.charter().is_some_and(|(target, _)| target.matches(good, categories))
                || module.monopoly_charter().is_some_and(|(target, _)| target.matches(good, categories))
        })
    }

    /// # Is Banned
    ///
    /// Whether any Ban module on this nation matches `good` with the given
    /// categories. Used to drop offers before they reach the open market.
    pub fn is_banned(&self, good: usize, categories: &[String]) -> bool {
        self.modules.iter().enumerate().any(|(idx, module)| {
            self.module_effectiveness(idx) >= 0.25
                && module.ban().is_some_and(|(target, _)| target.matches(good, categories))
        })
    }

    /// # Fill Tax Bags
    ///
    /// Walks the day's sales and adds owed tax to each seller's own bag.
    ///
    /// `sold` is `DealDay::sold`: (seller, good) -> (units, value).
    /// Only matching SalesTax modules contribute. The bag lives on the
    /// seller (pop or firm). Enforcement cost is recorded but not applied.
    /// `factuals` supplies goods so category matching can run.
    pub fn fill_tax_bags(
        &mut self,
        sold: &HashMap<(Actor, usize), (f64, f64)>,
        days_needs: f64,
        actors: &mut crate::game::actors::Actors,
        factuals: &Factuals,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 {
                continue;
            }
            let Some((target, rate, kind, applies_to, _cost)) = self.modules[idx].sales_tax() else {
                continue;
            };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 {
                continue;
            }
            let target = target.clone();
            for (&(seller, sale_good), &(units, value)) in sold {
                let categories = factuals
                    .goods
                    .get(&sale_good)
                    .map(|g| g.categories.as_slice())
                    .unwrap_or(&[]);
                if !target.matches(sale_good, categories) {
                    continue;
                }
                let matches = match applies_to {
                    AppliesTo::Both => true,
                    AppliesTo::Pops => matches!(seller, Actor::Pop(_)),
                    AppliesTo::Firms => matches!(seller, Actor::Firm(_)),
                };
                if !matches {
                    continue;
                }
                let owed = match kind {
                    TaxKind::Percent => value * rate_val,
                    TaxKind::Flat => units * rate_val,
                } * eff;
                if owed <= 0.0 {
                    continue;
                }
                match seller {
                    Actor::Pop(id) => {
                        if let Some(pop) = actors.pops.get_mut(&id) {
                            pop.pending_tax += owed;
                            self.record_pending_tax(Actor::Pop(id), idx, owed);
                        }
                    }
                    Actor::Firm(id) => {
                        if let Some(firm) = actors.firms.get_mut(&id) {
                            firm.pending_tax += owed;
                            self.record_pending_tax(Actor::Firm(id), idx, owed);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// # Fill Wealth Tax
    ///
    /// Charges rate × max(0, property value - floor) on each matching actor.
    /// Value is holdings at market price. Floor keeps actors from being
    /// taxed into nothing.
    pub fn fill_wealth_tax(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        market: &crate::game::market::Market,
        factuals: &crate::game::factuals::Factuals,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some((target, rate, floor, applies_to)) = self.modules[idx].wealth_tax() else { continue; };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            let target = target.clone();
            if matches!(applies_to, crate::game::module::AppliesTo::Both | crate::game::module::AppliesTo::Pops) {
                for (&pop_id, pop) in actors.pops.iter_mut() {
                    let value = pop_wealth(pop, market, &target, factuals);
                    let exempt = floor * pop.demographics.household.count.max(0.0);
                    let taxable = (value - exempt).max(0.0);
                    let owed = taxable * rate_val * eff;
                    if owed > 0.0 {
                        pop.pending_tax += owed;
                        self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                    }
                }
            }
            if matches!(applies_to, crate::game::module::AppliesTo::Both | crate::game::module::AppliesTo::Firms) {
                for (&firm_id, firm) in actors.firms.iter_mut() {
                    let value = firm_wealth(firm, market, &target, factuals);
                    let taxable = (value - floor).max(0.0);
                    let owed = taxable * rate_val * eff;
                    if owed > 0.0 {
                        firm.pending_tax += owed;
                        self.record_pending_tax(Actor::Firm(firm_id), idx, owed);
                    }
                }
            }
        }
    }

    /// # Fill Income Tax
    ///
    /// Charges rate × wages received (`pop.records.owner_pay`) on each pop.
    /// Owner wage and dividend paid that day. Firms are not charged.
    pub fn fill_income_tax(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some(rate) = self.modules[idx].income_tax() else { continue; };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            for (&pop_id, pop) in actors.pops.iter_mut() {
                let wages = pop.records.owner_pay;
                let owed = wages * rate_val * eff;
                if owed > 0.0 {
                    pop.pending_tax += owed;
                    self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                }
            }
        }
    }

    /// # Fill VAT
    ///
    /// Charges rate × max(0, output_value − input_cost) on each firm.
    /// Production value, already scaled by the runs done. Not sales.
    pub fn fill_vat(
        &mut self,
        actors: &mut crate::game::actors::Actors,
        days_needs: f64,
    ) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some(rate) = self.modules[idx].vat() else { continue; };
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            for (&firm_id, firm) in actors.firms.iter_mut() {
                let added = (firm.budget.output_value - firm.budget.input_cost).max(0.0);
                let owed = added * rate_val * eff;
                if owed > 0.0 {
                    firm.pending_tax += owed;
                    self.record_pending_tax(Actor::Firm(firm_id), idx, owed);
                }
            }
        }
    }

    /// # Bureaucracy And Enforcement
    ///
    /// Returns (bureaucracy, enforcement) the nation needs today.
    ///
    /// Base is 1 of each per 100 households. Tax complexity multiplies
    /// bureaucracy (VAT and wealth cost more than poll or baby).
    /// Enforcement starts at the base and rises as legitimacy falls.
    /// Administrative complexity weight of a single module.
    ///
    /// Single source of truth used by both [`Self::bureaucracy_needs`] and
    /// [`Self::allocate_admin_capacity`].
    pub fn module_admin_weight(module: &Module) -> f64 {
        match module {
            Module::SalesTax { .. } => 1.0,
            Module::PollTax { .. } => 0.5,
            Module::BabyTax { .. } => 0.5,
            Module::WealthTax { .. } => 1.5,
            Module::IncomeTax { .. } => 1.2,
            Module::Vat { .. } => 2.0,
            Module::Ban { .. } => 0.6,
            Module::Charter { .. } | Module::MonopolyCharter { .. } => 0.4,
            Module::PublicProvision { .. } => 0.5,
            Module::Tariff { .. } | Module::Subvention { .. } => 0.8,
            _ => 0.0,
        }
    }

    /// Enforcement weight of a single module, on top of the legitimacy scale
    /// of [`Self::bureaucracy_needs`]. A tariff needs customs enforcement as
    /// well as bureaucracy; no other module adds any.
    pub fn module_enforcement_weight(module: &Module) -> f64 {
        match module {
            Module::Tariff { .. } | Module::Subvention { .. } => 0.5,
            _ => 0.0,
        }
    }

    /// True if `module` is a provision (spending) law that pays coin out of the
    /// treasury rather than collecting it: [`Module::PublicProvision`] and
    /// [`Module::Subvention`]. It is never a revenue tax and adds nothing to
    /// [`Self::tax_load`].
    pub fn is_provision_law(module: &Module) -> bool {
        matches!(module, Module::PublicProvision { .. } | Module::Subvention { .. })
    }

    /// True if `module` is a tax that collects coin revenue directly.
    pub fn is_revenue_tax(module: &Module) -> bool {
        matches!(
            module,
            Module::SalesTax { .. }
                | Module::PollTax { .. }
                | Module::BabyTax { .. }
                | Module::WealthTax { .. }
                | Module::IncomeTax { .. }
                | Module::Vat { .. }
                | Module::Tariff { .. }
        )
    }


    /// Minimum admin-weighted mean module effectiveness a state must hold
    /// before it may enact further (non-emergency) laws. Below this the
    /// bureaucracy is already failing to staff what it has.
    pub const ADMIN_MIN_COVERAGE: f64 = 0.85;
    /// A single admin-weighted module below this effectiveness means the
    /// bureaucracy is strained (same threshold as the
    /// `BureaucracyReform` decree trigger).
    pub const ADMIN_MIN_MODULE_EFFECTIVENESS: f64 = 0.70;
    /// Mean effectiveness below which the marginal projection in
    /// [`Self::admin_can_support`] is applied (a fully funded state is trusted
    /// to have headroom; a partly strained one is not).
    pub const ADMIN_HEALTHY_COVERAGE: f64 = 0.98;
    /// Lowest projected coverage a partly strained state tolerates after a
    /// new law's extra bureaucracy/enforcement need is added.
    pub const ADMIN_MIN_PROJECTED_COVERAGE: f64 = 0.60;
    /// Heaviest admin weight an emergency (fiscal stress) revenue tax may carry
    /// to bypass the bureaucratic-strain gate.
    pub const EMERGENCY_TAX_MAX_ADMIN_WEIGHT: f64 = 1.0;

    /// Admin-weighted mean effectiveness (`0.0..=1.0`) of the modules that
    /// consume bureaucracy. `1.0` when no module carries admin weight.
    pub fn admin_coverage(&self) -> f64 {
        let mut weight = 0.0;
        let mut funded = 0.0;
        for (idx, m) in self.modules.iter().enumerate() {
            let w = Self::module_admin_weight(m);
            if w > 0.0 {
                weight += w;
                funded += w * self.module_effectiveness(idx);
            }
        }
        if weight > 0.0 { (funded / weight).clamp(0.0, 1.0) } else { 1.0 }
    }

    /// Lowest effectiveness among modules that consume bureaucracy (`1.0` if none).
    pub fn min_admin_effectiveness(&self) -> f64 {
        self.modules
            .iter()
            .enumerate()
            .filter(|(_, m)| Self::module_admin_weight(m) > 0.0)
            .map(|(idx, _)| self.module_effectiveness(idx))
            .fold(1.0, f64::min)
    }

    /// Coverage projected after adding `extra`, assuming today's funded supply
    /// stays fixed: `coverage × need_now / need_after`, taking the tighter of
    /// bureaucracy and enforcement.
    pub fn projected_admin_coverage(&self, extra: &Module) -> f64 {
        let complexity: f64 = self.modules.iter().map(Self::module_admin_weight).sum();
        let b_ratio = (1.0 + complexity) / (1.0 + complexity + Self::module_admin_weight(extra));
        let enf_scale = 1.0 + 2.0 * (1.0 - self.legitimacy.clamp(0.0, 1.0));
        let enf_c: f64 = self.modules.iter().map(Self::module_enforcement_weight).sum();
        let e_ratio = (enf_scale + enf_c) / (enf_scale + enf_c + Self::module_enforcement_weight(extra));
        self.admin_coverage() * b_ratio.min(e_ratio)
    }

    /// Bureaucratic-strain gate: can the state's administration absorb `extra`?
    ///
    /// - refuses when admin-weighted mean effectiveness is below
    ///   [`Self::ADMIN_MIN_COVERAGE`] (0.85) or any admin module is below
    ///   [`Self::ADMIN_MIN_MODULE_EFFECTIVENESS`] (0.70);
    /// - when mean effectiveness is under [`Self::ADMIN_HEALTHY_COVERAGE`]
    ///   (0.98), also refuses if [`Self::projected_admin_coverage`] would drop
    ///   below [`Self::ADMIN_MIN_PROJECTED_COVERAGE`] (0.60).
    pub fn admin_can_support(&self, extra: &Module) -> bool {
        let coverage = self.admin_coverage();
        if coverage < Self::ADMIN_MIN_COVERAGE
            || self.min_admin_effectiveness() < Self::ADMIN_MIN_MODULE_EFFECTIVENESS
        {
            return false;
        }
        if coverage < Self::ADMIN_HEALTHY_COVERAGE
            && self.projected_admin_coverage(extra) < Self::ADMIN_MIN_PROJECTED_COVERAGE
        {
            return false;
        }
        true
    }

    /// Nominal ad-valorem-equivalent tax load of one revenue-tax module.
    ///
    /// Percent sales tax, VAT and income tax count their rate; wealth tax counts
    /// twice its rate (it hits stocks); a tariff counts half its rate per
    /// direction (it only touches border trade; half again if good-specific);
    /// per-head poll / baby taxes and flat sales taxes count a flat `0.03`.
    /// Non-tax modules count `0.0`.
    pub fn module_tax_load(module: &Module) -> f64 {
        let rate_of = |p: &Price| match p {
            Price::Static(r) => r.max(0.0),
            Price::Unit { amount, .. } => (amount * 0.1).max(0.0),
        };
        match module {
            Module::SalesTax { rate, kind: TaxKind::Percent, .. } => rate_of(rate),
            Module::SalesTax { .. } | Module::PollTax { .. } | Module::BabyTax { .. } => 0.03,
            Module::Vat { rate } | Module::IncomeTax { rate } => rate_of(rate),
            Module::WealthTax { rate, .. } => 2.0 * rate_of(rate),
            Module::Tariff { good, rate, import, export } => {
                let dirs = (*import as u8 + *export as u8).max(1) as f64;
                let scope = if good.is_some() { 0.5 } else { 1.0 };
                0.5 * rate.max(0.0) * dirs * scope
            }
            _ => 0.0,
        }
    }

    /// Sum of [`Self::module_tax_load`] over the active revenue taxes.
    pub fn tax_load(&self) -> f64 {
        self.modules
            .iter()
            .filter(|m| Self::is_revenue_tax(m))
            .map(Self::module_tax_load)
            .sum()
    }

    /// Maximal taxation capacity: the tax load this state can sustain.
    ///
    /// `(0.20 + 0.06·cen + 0.04·intv + 0.03·agg)` clamped to `0.10..=0.35`,
    /// scaled by `(0.6 + 0.4·legitimacy)`, and by `1.25` under fiscal stress.
    pub fn tax_capacity(&self, fiscal_stress: bool) -> f64 {
        let cen = self.personality.centralization.clamp(-1.0, 1.0);
        let intv = self.personality.intervention.clamp(-1.0, 1.0);
        let agg = self.personality.aggression.clamp(-1.0, 1.0);
        let base = (0.20 + 0.06 * cen + 0.04 * intv + 0.03 * agg).clamp(0.10, 0.35);
        let stress = if fiscal_stress { 1.25 } else { 1.0 };
        base * (0.6 + 0.4 * self.legitimacy.clamp(0.0, 1.0)) * stress
    }

    /// Whether the state has the capacity to enact `module`.
    ///
    /// - Full default: revenue taxes bypass both gates (last-chance rescue).
    /// - Fiscal stress: revenue taxes with admin weight up to
    ///   [`Self::EMERGENCY_TAX_MAX_ADMIN_WEIGHT`] bypass the bureaucratic-strain
    ///   gate (a cheap tax is the cure, not the strain).
    /// - Otherwise [`Self::admin_can_support`] must hold, and a revenue tax must
    ///   also fit `tax_load + new_load <= tax_capacity`.
    pub fn law_fits_capacity(&self, module: &Module, in_default: bool, fiscal_stress: bool) -> bool {
        let is_tax = Self::is_revenue_tax(module);
        if in_default && is_tax {
            return true;
        }
        let emergency_tax = fiscal_stress
            && is_tax
            && Self::module_admin_weight(module) <= Self::EMERGENCY_TAX_MAX_ADMIN_WEIGHT;
        if !emergency_tax && !self.admin_can_support(module) {
            return false;
        }
        if is_tax && self.tax_load() + Self::module_tax_load(module) > self.tax_capacity(fiscal_stress) {
            return false;
        }
        true
    }

    pub fn bureaucracy_needs(&self, households: f64) -> (f64, f64) {
        let base = (households / 100.0).max(0.0);
        let complexity: f64 = self.modules.iter().map(Self::module_admin_weight).sum();
        let mut bureaucracy = base * (1.0 + complexity);
        if self.has_bureaucracy_reform() {
            bureaucracy *= 0.80;
        }
        // Enforcement rises as legitimacy falls. At 1.0 legitimacy it's
        // just the base; at 0.0 it's 3× base.
        let enforce_scale = 1.0 + 2.0 * (1.0 - self.legitimacy.clamp(0.0, 1.0));
        let enforcement_complexity: f64 = self.modules.iter().map(Self::module_enforcement_weight).sum();
        let mut enforcement = base * (enforce_scale + enforcement_complexity);
        if self.has_military_reform() {
            enforcement *= 0.85;
        }
        (bureaucracy, enforcement)
    }

    /// # Fill Baby Tax
    ///
    /// For each BabyTax module, charges rate × live births × household
    /// count on every pop. Live births are those that survived infant
    /// mortality this update.
    pub fn fill_baby_tax(&mut self, actors: &mut crate::game::actors::Actors, days_needs: f64) {
        self.ensure_module_stats();
        let active: Vec<(usize, f64)> = self
            .modules
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| {
                let eff = self.module_effectiveness(idx);
                if eff <= 0.0 { return None; }
                let rate = m.baby_tax()?.resolve(days_needs)?;
                (rate > 0.0).then_some((idx, rate * eff))
            })
            .collect();
        if active.is_empty() {
            return;
        }
        for (&pop_id, pop) in actors.pops.iter_mut() {
            let live = pop.demographics.household.live_births;
            if live > 0.0 {
                let births = live * pop.demographics.household.count.max(0.0);
                if births > 0.0 {
                    for &(idx, eff_rate) in &active {
                        let owed = births * eff_rate;
                        if owed > 0.0 {
                            pop.pending_tax += owed;
                            self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                        }
                    }
                }
                pop.demographics.household.live_births = 0.0;
            }
        }
    }

    /// # Fill Poll Tax
    ///
    /// For each PollTax module, counts matching people in each pop
    /// (household count × targeted age/sex bands) and adds rate × count
    /// to the pop's pending_tax.
    pub fn fill_poll_tax(&mut self, actors: &mut crate::game::actors::Actors, days_needs: f64) {
        self.ensure_module_stats();
        let len = self.modules.len();
        for idx in 0..len {
            let eff = self.module_effectiveness(idx);
            if eff <= 0.0 { continue; }
            let Some((target, rate, applies_to)) = self.modules[idx].poll_tax() else { continue; };
            if !matches!(applies_to, crate::game::module::AppliesTo::Both | crate::game::module::AppliesTo::Pops) {
                continue;
            }
            let rate_val = rate.resolve(days_needs).unwrap_or(0.0);
            if rate_val <= 0.0 { continue; }
            for (&pop_id, pop) in actors.pops.iter_mut() {
                let count = targeted_people(&pop.demographics.household, target);
                let owed = count * rate_val * eff;
                if owed > 0.0 {
                    pop.pending_tax += owed;
                    self.record_pending_tax(Actor::Pop(pop_id), idx, owed);
                }
            }
        }
    }

    /// # Collect Taxes
    ///
    /// Pulls coin from each seller's tax bag up to the amount in the bag,
    /// scaled by legitimacy.
    ///
    /// The fraction actually demanded is `legitimacy` (clamped 0.2..=1.0)
    /// so low legitimacy raises dodge. Partial collection is still allowed
    /// if the seller lacks coin. The collected coin goes into the nation's
    /// property. The ruler share is paid to the ruler pop when set.
    /// Returns the total coin collected.
    pub fn collect_taxes(&mut self, coin: usize, actors: &mut crate::game::actors::Actors) -> f64 {
        self.ensure_module_stats();
        let compliance = self.legitimacy.clamp(0.2, 1.0);
        let mut collected = 0.0;
        let pending_map = std::mem::take(&mut self.pending_by_module);
        // Collect from pops. Dodged and unpaid portions do not carry over.
        for (&pop_id, pop) in actors.pops.iter_mut() {
            if pop.pending_tax <= 0.0 {
                continue;
            }
            let owed = pop.pending_tax * compliance;
            let paid = pop.pay_up_to(coin, owed);
            if paid > 0.0 {
                self.receive(coin, paid);
                collected += paid;
                if let Some(entries) = pending_map.get(&Actor::Pop(pop_id)) {
                    let sum: f64 = entries.iter().map(|(_, v)| *v).sum();
                    if sum > 0.0 {
                        for &(idx, part) in entries {
                            if let Some(stats) = self.module_stats.get_mut(idx) {
                                stats.today_revenue += paid * (part / sum);
                            }
                        }
                    }
                }
            }
            pop.pending_tax = 0.0;
        }
        // Collect from firms. Dodged and unpaid portions do not carry over.
        for (&firm_id, firm) in actors.firms.iter_mut() {
            if firm.pending_tax <= 0.0 {
                continue;
            }
            let owed = firm.pending_tax * compliance;
            let paid = firm.release_good(coin, owed);
            if paid > 0.0 {
                self.receive(coin, paid);
                collected += paid;
                if let Some(entries) = pending_map.get(&Actor::Firm(firm_id)) {
                    let sum: f64 = entries.iter().map(|(_, v)| *v).sum();
                    if sum > 0.0 {
                        for &(idx, part) in entries {
                            if let Some(stats) = self.module_stats.get_mut(idx) {
                                stats.today_revenue += paid * (part / sum);
                            }
                        }
                    }
                }
            }
            firm.pending_tax = 0.0;
        }
        collected
    }

    /// # Cover Firm Losses
    ///
    /// If the nation owns a firm for a PublicProvision (majority stake),
    /// any negative cash on that firm is instantly covered from treasury
    /// or printed when `allow_debt` is set. The firm itself never goes
    /// negative.
    /// # Ensure Owned Firms
    ///
    /// Creates any missing owned firm for `PublicProvision` modules configured
    /// with `owned_firm: Some(id)` (`Some(0)` allocates a fresh firm id;
    /// `owned_firm: None` is buy-and-resell only and does not spawn a firm).
    ///
    /// Looks up an actual process outputting the provision good, registers
    /// the firm in `market.firms` and `market.ownership`, and mints shares.
    pub fn ensure_owned_firms(
        &mut self,
        factuals: &mut crate::game::factuals::Factuals,
        market: &mut Market,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        next_id: &mut usize,
    ) {
        let need: Vec<(usize, usize, f64, usize)> = self
            .modules
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let (good, target_units, _, _, owned) = m.public_provision()?;
                let requested = owned?;
                if requested > 0 && firms.get(&requested).is_some_and(|f| !f.dead) {
                    return None;
                }
                Some((i, good, target_units, requested))
            })
            .collect();
        for (i, good, target_units, requested) in need {
            let Some(process_id) = pick_provision_process(factuals, good) else {
                continue;
            };
            let id = if requested == 0 {
                let allocated = *next_id;
                *next_id += 1;
                allocated
            } else {
                *next_id = (*next_id).max(requested + 1);
                requested
            };
            let mut firm = crate::game::firm::Firm::new(id, format!("public firm {}", id));
            let share = crate::game::share::share_id(id);
            crate::game::share::ensure_abstract(factuals);
            if !factuals.goods.contains_key(&share) {
                let mut s = crate::game::share::abstract_share();
                s.id = share;
                s.name = format!("share of firm {}", id);
                s.class = Some(crate::game::good::SHARE_BASE);
                factuals.goods.insert(share, s);
            }
            let whole = crate::game::good::SHARES_PER_FIRM.floor();
            let nation_shares = (whole * 0.6).floor().max(1.0);
            self.receive(share, nation_shares);
            firm.property.entry(share).or_default().quantity += (whole - nation_shares).max(0.0);
            firm.shares_outstanding = nation_shares;
            firm.strategy.lines.push(crate::game::firm::StrategyLine {
                process: process_id,
                target_runs: target_units,
                status: crate::game::firm::LineStatus::Active,
            });
            firm.production_line.push(crate::game::firm::ProductionLine {
                process: process_id,
                target: Some(target_units),
                inputs: factuals
                    .get_process(process_id)
                    .map(crate::game::firm::optional_goods)
                    .unwrap_or_default(),
                attempted: 0.0,
                completed: 0.0,
            });
            firms.insert(id, firm);
            market.firms.insert(id);
            let subject = crate::game::market::OwnershipSubject::Firm(id);
            if !market.ownership.iter().any(|row| row.subject == subject && row.holder == Actor::Nation(self.id)) {
                market.ownership.push(crate::game::market::OwnershipRight {
                    subject,
                    holder: Actor::Nation(self.id),
                    fraction: 1.0,
                });
            }
            if let crate::game::module::Module::PublicProvision { owned_firm, .. } = &mut self.modules[i] {
                *owned_firm = Some(id);
            }
        }

        // Ensure the nation's de facto internal bureaucracy firm exists whenever
        // a bureaucracy-producing process (good 111, preferring process 121) is
        // defined in the world factuals. Private firms do not spawn for it.
        let needs_bureaucracy_firm = match self.bureaucracy_firm {
            Some(fid) => firms.get(&fid).map_or(true, |f| f.dead),
            None => true,
        };
        if needs_bureaucracy_firm {
            let proc_id = factuals
                .processes
                .get(&121)
                .filter(|p| p.outputs.iter().any(|o| o.good == 111))
                .map(|p| p.id)
                .or_else(|| pick_provision_process(factuals, 111));
            if let Some(process_id) = proc_id {
                let id = *next_id;
                *next_id += 1;
                let mut firm = crate::game::firm::Firm::new(id, format!("{} chancellery", self.name));
                let share = crate::game::share::share_id(id);
                crate::game::share::ensure_abstract(factuals);
                if !factuals.goods.contains_key(&share) {
                    let mut s = crate::game::share::abstract_share();
                    s.id = share;
                    s.name = format!("share of firm {}", id);
                    s.class = Some(crate::game::good::SHARE_BASE);
                    factuals.goods.insert(share, s);
                }
                let whole = crate::game::good::SHARES_PER_FIRM.floor();
                let nation_shares = (whole * 0.6).floor().max(1.0);
                self.receive(share, nation_shares);
                firm.property.entry(share).or_default().quantity += (whole - nation_shares).max(0.0);
                firm.shares_outstanding = nation_shares;
                firm.strategy.lines.push(crate::game::firm::StrategyLine {
                    process: process_id,
                    target_runs: 1.0,
                    status: crate::game::firm::LineStatus::Active,
                });
                firm.production_line.push(crate::game::firm::ProductionLine {
                    process: process_id,
                    target: Some(1.0),
                    inputs: factuals
                        .get_process(process_id)
                        .map(crate::game::firm::optional_goods)
                        .unwrap_or_default(),
                    attempted: 0.0,
                    completed: 0.0,
                });
                // Modest coin-conserving operating seed from treasury if available.
                if let Some(coin) = market.principal() {
                    let seed = (self.holding(coin) * 0.10).min(5.0);
                    if seed > 0.0 {
                        let paid = self.pay_out(coin, seed);
                        if paid > 0.0 {
                            firm.receive_good(coin, paid);
                        }
                    }
                }
                firms.insert(id, firm);
                market.firms.insert(id);
                let subject = crate::game::market::OwnershipSubject::Firm(id);
                if !market.ownership.iter().any(|row| row.subject == subject && row.holder == Actor::Nation(self.id)) {
                    market.ownership.push(crate::game::market::OwnershipRight {
                        subject,
                        holder: Actor::Nation(self.id),
                        fraction: 1.0,
                    });
                }
                self.bureaucracy_firm = Some(id);
            }
        }
    }

    /// Syncs the internal bureaucracy firm's daily `target_runs` to the nation's
    /// current bureaucracy need (`bureaucracy_needs(households).0.max(1.0)`).
    pub fn sync_bureaucracy_firm_target(
        &self,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        factuals: &crate::game::factuals::Factuals,
        households: f64,
    ) {
        let Some(firm_id) = self.bureaucracy_firm else { return; };
        let Some(firm) = firms.get_mut(&firm_id) else { return; };
        if firm.dead {
            return;
        }
        let target = self.bureaucracy_needs(households).0.max(1.0);
        if let Some(line) = firm.strategy.lines.first_mut() {
            line.target_runs = target;
        }
        if let Some(pline) = firm.production_line.first_mut() {
            pline.target = Some(target);
        } else if let Some(sline) = firm.strategy.lines.first() {
            firm.production_line.push(crate::game::firm::ProductionLine {
                process: sline.process,
                target: Some(target),
                inputs: factuals
                    .get_process(sline.process)
                    .map(crate::game::firm::optional_goods)
                    .unwrap_or_default(),
                attempted: 0.0,
                completed: 0.0,
            });
        }
    }

    /// Covers daily operating losses (`input_cost + wage - sold_value`) on
    /// owned firms (including the internal bureaucracy firm) and returns the
    /// coin minted via debt.
    pub fn cover_firm_losses(
        &mut self,
        firms: &mut std::collections::HashMap<usize, crate::game::firm::Firm>,
        coin: usize,
    ) -> f64 {
        let mut minted = 0.0;
        self.ensure_module_stats();
        let covers: Vec<(usize, usize, bool)> = self.modules.iter().enumerate().filter_map(|(idx, m)| {
            m.public_provision().and_then(|(_, _, _, allow_debt, owned)| owned.map(|id| (idx, id, allow_debt)))
        }).collect();
        for (mod_idx, firm_id, allow_debt) in covers {
            let Some(firm) = firms.get_mut(&firm_id) else { continue; };
            let expenses = firm.budget.input_cost + firm.budget.wage;
            let loss = (expenses - firm.budget.sold_value).max(0.0);
            if loss <= 0.0 { continue; }
            let have = self.holding(coin);
            // During a budgetary crisis, cover losses only from treasury coin on hand.
            if loss > have && allow_debt && !self.in_budgetary_crisis() {
                minted += self.print_debt_capped(coin, loss - have);
            }
            let paid = self.pay_out(coin, loss);
            if paid > 0.0 {
                firm.receive_good(coin, paid);
                self.last_day.losses_covered += paid;
                if let Some(stats) = self.module_stats.get_mut(mod_idx) {
                    stats.today_cost += paid;
                }
            }
        }
        // Also cover operating losses (and ensure a modest operating float so a Day-1
        // zero-treasury spawn can buy clerical_work and paper) on the internal bureaucracy firm.
        if let Some(firm_id) = self.bureaucracy_firm {
            if let Some(firm) = firms.get_mut(&firm_id) {
                if !firm.dead {
                    let expenses = firm.budget.input_cost + firm.budget.wage;
                    let loss = (expenses - firm.budget.sold_value).max(0.0);
                    let min_float = 10.0;
                    let float_top_up = if !self.in_full_default() {
                        (min_float - (firm.holding(coin) + loss)).max(0.0)
                    } else {
                        0.0
                    };
                    let need = loss + float_top_up;
                    if need > 0.0 {
                        // No new debt for the chancellery during a budgetary crisis;
                        // it is still funded from treasury coin on hand.
                        let allow_debt = !self.in_budgetary_crisis();
                        let have = self.holding(coin);
                        if need > have && allow_debt {
                            minted += self.print_debt_capped(coin, need - have);
                        }
                        let paid = self.pay_out(coin, need);
                        if paid > 0.0 {
                            firm.receive_good(coin, paid);
                            self.last_day.losses_covered += paid;
                        }
                    } else {
                        // Remit surplus coin above a working-capital reserve back to the state treasury
                        // (Market::pay_dividends only pays Actor::Pop owners, so state-owned chancellery
                        // profits would otherwise stay trapped on the firm).
                        let reserve = 50.0;
                        let surplus = (firm.holding(coin) - reserve).max(0.0);
                        if surplus > 0.0 {
                            let remitted = firm.release_good(coin, surplus);
                            if remitted > 0.0 {
                                self.receive(coin, remitted);
                            }
                        }
                    }
                }
            }
        }
        minted
    }

    /// # Print Debt
    ///
    /// Adds `amount` coin to the treasury and records it as debt.
    /// Used when a PublicProvision or loss coverage is short and
    /// `allow_debt` is set. Returns the coin minted.
    pub fn print_debt(&mut self, coin: usize, amount: f64) -> f64 {
        if amount > 0.0 && amount.is_finite() {
            self.receive(coin, amount);
            self.debt += amount;
            amount
        } else {
            0.0
        }
    }

    /// # Drift Personality
    ///
    /// Moves this nation's personality toward the weighted average of its
    /// leaders (ruler, senators, ministers) at `self.personality.gov_drift_rate()`.
    pub fn drift_personality(&mut self, leaders: &[(Personality, f64)]) {
        let total: f64 = leaders
            .iter()
            .filter(|(_, w)| w.is_finite() && *w > 0.0)
            .map(|(_, w)| *w)
            .sum();
        if total <= 0.0 {
            return;
        }
        let mut avg = Personality::default();
        for (p, w) in leaders {
            if !w.is_finite() || *w <= 0.0 {
                continue;
            }
            let frac = *w / total;
            avg.aggression += p.aggression * frac;
            avg.novelty += p.novelty * frac;
            avg.centralization += p.centralization * frac;
            avg.intervention += p.intervention * frac;
        }
        let rate = self.personality.gov_drift_rate();
        self.personality = self.personality.inherit(&avg, rate);
    }

    /// Updates the 20-day rolling revenue EMA from today's collected tax.
    pub fn update_revenue_ema(&mut self, collected: f64) {
        let c = collected.max(0.0);
        if c > 0.0 {
            if self.revenue_ema <= 0.0 {
                self.revenue_ema = c;
            } else {
                self.revenue_ema += (c - self.revenue_ema) / 20.0;
            }
        } else if self.revenue_ema > 0.0 {
            self.revenue_ema *= 0.95;
        }
    }

    /// Maximum sustainable debt from rolling revenue and personality.
    pub fn debt_cap(&self) -> f64 {
        self.revenue_ema.max(1.0) * self.personality.gov_debt_cap_days()
    }

    /// Recomputes `debt_brake` in `0.0..=1.0` from `debt / debt_cap`.
    /// Full spending (`1.0`) up to 50% of cap, smoothly throttling to `0.0` at 100%.
    pub fn update_debt_brake(&mut self) {
        let cap = self.debt_cap();
        let ratio = if cap > 0.0 { (self.debt / cap).max(0.0) } else { 0.0 };
        self.debt_brake = if ratio <= 0.5 {
            1.0
        } else {
            (1.0 - (ratio - 0.5) * 2.0).clamp(0.0, 1.0)
        };
    }

    /// Prints debt up to `amount`, strictly bounded so `self.debt <= self.debt_cap()`.
    pub fn print_debt_capped(&mut self, coin: usize, amount: f64) -> f64 {
        if amount <= 0.0 || !amount.is_finite() {
            return 0.0;
        }
        let room = (self.debt_cap() - self.debt).max(0.0);
        let take = amount.min(room);
        if take > 0.0 {
            self.print_debt(coin, take)
        } else {
            0.0
        }
    }

    /// Pays down outstanding debt using treasury coin above `reserve_floor`.
    ///
    /// Returns the coin removed from circulation (caller must book it as a
    /// ledger sink on `day.coins[coin].destroyed`).
    pub fn service_debt(&mut self, coin: usize, reserve_floor: f64) -> f64 {
        if self.debt <= 0.0 {
            return 0.0;
        }
        let have = self.holding(coin);
        let avail = (have - reserve_floor.max(0.0)).max(0.0);
        let repay = self.debt.min(avail);
        if repay <= 0.0 {
            return 0.0;
        }
        let paid = self.pay_out(coin, repay);
        if paid > 0.0 {
            self.debt = (self.debt - paid).max(0.0);
            self.last_day.debt_paid += paid;
        }
        paid
    }

    /// Daily spending envelope `(total_budget, military_budget, subsidy_budget)`
    /// derived from rolling revenue, excess treasury above the target cash
    /// buffer, personality shares, and `debt_brake`.
    ///
    /// During Full Default (`debt_crisis && interest_crisis`), all secondary
    /// expenses (military, subsidies, ruler dividends, and future institutional
    /// transfers) collapse to `0.0` while the government attempts to salvage
    /// solvency.
    pub fn budget_envelope(&self, coin: usize) -> (f64, f64, f64) {
        if self.in_full_default() {
            // TODO(future): when institutional transfers/stipends are funded
            // from the national budget, collapse those here as well.
            return (0.0, 0.0, 0.0);
        }
        let buffer_target = self.revenue_ema * self.personality.gov_buffer_days();
        let excess = (self.holding(coin) - buffer_target).max(0.0);
        let base = self.revenue_ema + excess * 0.25;
        let total = (base * self.debt_brake).max(0.0);
        let military = total * self.personality.gov_military_share();
        let subsidy = total * self.personality.gov_subsidy_share();
        (total, military, subsidy)
    }

    /// Smallest wage per soldier household, for markets that price basic
    /// needs at or near 0.
    pub const MIN_SOLDIER_WAGE: f64 = 0.5;

    /// Daily replenishment cost of one soldier household's gear: blades (17),
    /// armor (116), and supplies (117) at their decay rate and market price.
    pub fn soldier_gear_upkeep(&self, market: &Market, factuals: &Factuals) -> f64 {
        let mut gear = 0.0;
        for good in [17usize, 116, 117] {
            let decay = factuals.goods.get(&good).map(|g| g.decay_rate).unwrap_or(0.05);
            let price = market.price(good).max(0.01);
            gear += decay * price;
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
                let mp = market.price(*good).max(0.01);
                let resale = match pricing {
                    PublicPricing::Competitive => mp,
                    PublicPricing::Margin(margin) => (mp * (1.0 + *margin)).max(0.01),
                    PublicPricing::Fixed(price) => match price {
                        Price::Static(v) => (*v).max(0.01),
                        _ => mp * 0.7,
                    },
                    PublicPricing::Free => 0.0,
                };
                let net_cost = (mp - resale).max(mp * 0.1).max(0.01);
                *target_units = (per_mod / net_cost).clamp(0.0, 5000.0);
            }
        }
    }

    /// Multiple of the cash buffer the treasury keeps reserved before the
    /// ruler dividend skims surplus. Kept at or above the GoodwillDisbursement
    /// thresholds (1.15x / 1.6x buffer) so daily dividends do not starve it.
    pub const RULER_DIVIDEND_RESERVE_MULT: f64 = 1.6;

    /// Pays a remainder dividend to the ruler pop out of treasury surplus
    /// above RULER_DIVIDEND_RESERVE_MULT times the target cash buffer once
    /// debt is cleared.
    pub fn pay_ruler_dividend(
        &mut self,
        coin: usize,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
    ) -> f64 {
        if self.debt > 1e-6 || self.in_full_default() {
            return 0.0;
        }
        let Some(ruler_id) = self.ruler else { return 0.0; };
        let Some(pop) = pops.get_mut(&ruler_id) else { return 0.0; };
        // Reserve the disbursement headroom: only skim surplus above
        // RULER_DIVIDEND_RESERVE_MULT * buffer_target, so the treasury can
        // stay above the GoodwillDisbursement threshold between law reviews.
        let buffer_target = (self.revenue_ema * self.personality.gov_buffer_days()).max(10.0);
        let surplus = (self.holding(coin) - buffer_target * Self::RULER_DIVIDEND_RESERVE_MULT).max(0.0);
        if surplus <= 1e-6 {
            return 0.0;
        }
        let decen = (1.0 - self.personality.centralization.clamp(-1.0, 1.0)) * 0.5;
        let share = (self.ruler_share.clamp(0.0, 1.0) + 0.5 * decen).clamp(0.1, 0.75);
        let paid = self.pay_out(coin, surplus * share);
        if paid > 0.0 {
            pop.receive_payment(coin, paid);
            self.last_day.ruler_dividend += paid;
        }
        paid
    }

    /// # Accrue Interest
    ///
    /// Adds one day's interest to the debt. Rate is 5% per 50 days.
    pub fn accrue_interest(&mut self) {
        if self.debt > 0.0 {
            self.debt += self.debt * self.interest_rate;
        }
    }

    /// Base number of consecutive days a nation has in Full Default to salvage
    /// its finances before completing total default and regime collapse.
    pub const DEFAULT_GRACE_BASE_DAYS: f64 = 30.0;

    /// True when either crisis flag (`debt_crisis` or `interest_crisis`) is active.
    pub fn in_budgetary_crisis(&self) -> bool {
        self.debt_crisis || self.interest_crisis
    }

    /// True when both crisis flags (`debt_crisis` and `interest_crisis`) are active
    /// (Full Default / last-chance solvency window).
    pub fn in_full_default(&self) -> bool {
        self.debt_crisis && self.interest_crisis
    }

    /// # Check Crises
    ///
    /// Sets the two crisis flags.
    ///
    /// `gdp` is a rough daily product measure (sum of traded value or
    /// similar). `tax_revenue` is coin collected today.
    /// Debt > GDP → `debt_crisis`. Interest due > tax_revenue → `interest_crisis`.
    /// Either flag triggers a Budgetary Crisis; both true triggers Full Default.
    pub fn check_crises(&mut self, gdp: f64, tax_revenue: f64) {
        let interest_due = self.debt * self.interest_rate;
        self.debt_crisis = self.debt > gdp.max(0.0);
        self.interest_crisis = interest_due > tax_revenue.max(0.0);
    }

    /// # Apply Crises
    ///
    /// Applies daily fiscal and political pressure from [`Self::check_crises`].
    ///
    /// - One flag (Budgetary Crisis): interest rate steps up, legitimacy and
    ///   authority take a small push down.
    /// - Both flags (Full Default): sharper legitimacy/authority pressure and
    ///   elevated borrowing rate during the last-chance salvage window; actual
    ///   debt cancellation and regime collapse happen in [`Self::complete_default`]
    ///   if the nation fails to exit Full Default within [`Self::default_grace_days`].
    pub fn apply_crises(&mut self) {
        let base = 0.05 / 50.0;
        if self.in_full_default() {
            // Full Default salvage window: severe daily political & credit pressure.
            self.interest_rate = (self.interest_rate * 1.1).min(base * 4.0);
            self.legitimacy_push -= 0.15;
            self.authority_push -= 0.10;
        } else if self.in_budgetary_crisis() {
            // Budgetary crisis (single flag). Rate steps up to at most 2x base,
            // small mood hit. Only Full Default reaches 4x base.
            self.interest_rate = (self.interest_rate * 1.1).min(base * 2.0);
            self.legitimacy_push -= 0.05;
            self.authority_push -= 0.03;
        } else {
            // Outside crisis, borrowing cost relaxes back toward the base rate.
            self.interest_rate = (self.interest_rate * 0.95).max(base);
        }
    }

    /// Days the nation gets in Full Default to salvage its position before
    /// completing total default.
    ///
    /// Base is [`Self::DEFAULT_GRACE_BASE_DAYS`] (30 days), scaled from `0.5x`
    /// to `1.5x` (15..=45 days) by `legitimacy`, `authority`, and `avg_mood`
    /// (popularity proxy).
    ///
    /// Future hooks:
    /// - TODO(future): scale by unlocked financial/administrative technologies
    ///   (e.g. central banking, sovereign bond markets).
    /// - TODO(future): scale by creditor relations and sovereign credit reputation.
    /// - TODO(future): scale by support from joined `self.institutions`.
    pub fn default_grace_days(&self, avg_mood: f64) -> u64 {
        let leg = self.legitimacy.clamp(0.0, 1.0);
        let auth = self.authority.clamp(0.0, 1.0);
        let mood = avg_mood.clamp(0.0, 1.0);
        let composite = (leg + auth + mood) / 3.0;
        let mult = 0.5 + composite; // 0.5..=1.5
        (Self::DEFAULT_GRACE_BASE_DAYS * mult).round().max(1.0) as u64
    }

    /// Advances the Full Default countdown by one day.
    ///
    /// Resets `full_default_days` to `0` immediately if the nation exits Full
    /// Default. When `full_default_days` reaches [`Self::default_grace_days`],
    /// completes the default via [`Self::complete_default`] and returns `true`.
    pub fn step_default_countdown(&mut self, day: u64, avg_mood: f64) -> bool {
        if !self.in_full_default() {
            self.full_default_days = 0;
            return false;
        }
        self.full_default_days = self.full_default_days.saturating_add(1);
        if self.full_default_days >= self.default_grace_days(avg_mood) {
            self.complete_default(day);
            return true;
        }
        false
    }

    /// Completes a total sovereign default:
    /// 1. Closes all non-revenue / expense laws (`PublicProvision`, `Ban`,
    ///    `Charter`, `MonopolyCharter`), clears active decrees, and zeros
    ///    military target size and enforcement pressure while keeping revenue
    ///    taxes intact so the post-default state can rebuild revenue.
    /// 2. Cancels all outstanding debts immediately and resets crisis flags.
    /// 3. Records the default in [`Self::law_history`].
    /// 4. Triggers radical government upheaval via [`Self::on_regime_collapse`].
    pub fn complete_default(&mut self, day: u64) {
        self.ensure_module_stats();
        let mut closed_spending = 0usize;
        for idx in (0..self.modules.len()).rev() {
            if !Self::is_revenue_tax(&self.modules[idx]) {
                self.remove_module(idx);
                closed_spending += 1;
            }
        }
        self.active_decrees.clear();
        self.military.target_size = 0.0;
        self.enforcement_pressure = 0.0;

        let cancelled_debt = self.debt;
        self.debt = 0.0;
        self.interest_rate = 0.05 / 50.0;
        self.debt_crisis = false;
        self.interest_crisis = false;
        self.debt_brake = 1.0;
        self.full_default_days = 0;
        self.default_count = self.default_count.saturating_add(1);

        self.law_history.push(LawChange {
            day,
            action: LawAction::Defaulted,
            summary: format!(
                "Total default #{}: cancelled {:.1} debt, closed {} spending law(s)",
                self.default_count, cancelled_debt, closed_spending
            ),
            authority_cost: 0.0,
            reason: "full default grace period expired; regime collapse".to_string(),
        });

        self.on_regime_collapse(day);
    }

    /// Radical government upheaval hook triggered by [`Self::complete_default`].
    ///
    /// Flips the government's personality axes toward a reactionary/revolutionary
    /// stance and resets legitimacy and authority to fragile post-collapse levels.
    ///
    /// Future hooks:
    /// - TODO(future): Depose / replace `self.ruler` pop or transition the
    ///   regime type (e.g. republic, junta, oligarchy, revolutionary council).
    /// - TODO(future): Trigger civil unrest / rebellion events and pop mood shocks.
    /// - TODO(future): Apply creditor / market trust shock (borrowing lockout or
    ///   risk premium on future sovereign debt).
    /// - TODO(future): Split or detach joined `self.institutions` and revoke charters.
    fn on_regime_collapse(&mut self, _day: u64) {
        let flip = |v: f64| -> f64 {
            if v.abs() < 0.15 {
                if v >= 0.0 { -0.50 } else { 0.50 }
            } else {
                (-v).clamp(-1.0, 1.0)
            }
        };
        self.personality.aggression = flip(self.personality.aggression);
        self.personality.novelty = flip(self.personality.novelty);
        self.personality.centralization = flip(self.personality.centralization);
        self.personality.intervention = flip(self.personality.intervention);

        self.legitimacy = 0.25;
        self.authority = 0.25;
        self.legitimacy_push = 0.0;
        self.authority_push = 0.0;
    }

    /// Coin the nation can put toward a buy today: treasury coin, plus the
    /// remaining debt headroom `(debt_cap() - debt)` when `allow_debt`.
    pub fn buying_power(&self, coin: usize, allow_debt: bool) -> f64 {
        let have = self.holding(coin).max(0.0);
        if allow_debt {
            have + (self.debt_cap() - self.debt).max(0.0)
        } else {
            have
        }
    }

    /// The nation's bid for `good`, seeded from the market price (at least
    /// 0.01, the floor its buys always paid) on first use.
    fn nation_bid(&mut self, market: &Market, good: usize) -> f64 {
        let seed = market.price(good).max(0.01);
        let bid = *self.buy_bids.entry(good).or_insert(seed);
        if bid.is_finite() && bid > 0.0 { bid } else { seed }
    }

    /// Moves the nation's bid for `good` after one buy, like other buyers:
    /// up by `deal.step_max` when no affordable offer was found or when it was
    /// priced out by every ask it met (by the gap plus `deal.step`, at most
    /// `step_max`), never past what its buying power can pay for one unit;
    /// then pulled toward the market price by `deal.quote_pull_strength`.
    /// A buy that filled does not raise.
    fn step_nation_bid(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        good: usize,
        bid: f64,
        unmet: bool,
        gap: Option<f64>,
        power: f64,
        bid_ceiling: Option<f64>,
    ) {
        let config = &factuals.config.deal;
        let price = market.price(good).max(0.01);
        let cap = bid_ceiling.filter(|c| c.is_finite() && *c > 0.0);
        let mut next = bid;
        if let Some(c) = cap {
            if next > c {
                // Ease runaway bids back down to the budget/return ceiling.
                next = c;
            }
        }
        if unmet && power + 1e-12 >= next {
            if cap.map_or(true, |c| next + 1e-12 < c) {
                let step = match gap {
                    Some(gap) if gap.is_finite() && gap > 0.0 => (gap + config.step).min(config.step_max),
                    _ => config.step_max,
                };
                next = next * (1.0 + step.max(0.0));
                // Never bid more than the nation could pay for one unit.
                if next > power {
                    next = power.max(bid);
                }
                if let Some(c) = cap {
                    next = next.min(c);
                }
            }
        } else if !unmet {
            // Order filled: gently minimize cost when the bid sits near the soft ceiling.
            if let Some(c) = cap {
                if next > c * 0.85 {
                    let ease = config.step.max(0.02);
                    next = (next * (1.0 - ease)).max(price * 0.5).max(1e-9);
                }
            }
        }
        if config.quote_pull_strength > 0.0 {
            next = crate::game::deal::market_pull(next, price, config.quote_pull_strength, config.quote_pull_scale).max(1e-9);
        }
        if let Some(c) = cap {
            next = next.min(c);
        }
        self.buy_bids.insert(good, next);
    }

    /// One government buy of up to `want` units of `good` from the posted
    /// offers, at the nation's own bid, recorded on the day's `ShopBook`
    /// like any other buyer's bid.
    ///
    /// With `deal.enabled`, an offer is only taken when its seller's posted
    /// ask is at or under the nation's bid, and the trade pays the midpoint
    /// of bid and ask, as other deals do. An offer with no posted ask (the
    /// day's asks not posted yet, or deals off) trades at the market price.
    ///
    /// The units sought are capped by what [`Self::buying_power`] can pay at
    /// the bid, so a broke nation at its debt cap records no demand. Sought
    /// units add to `book.sought`; bought units add to `book.volume` and the
    /// day's traded value; units left unmet add to the stand-in bid (and to
    /// priced-out units when asks were above the bid). Returns
    /// `(coin_minted, units_bought)`.
    #[allow(clippy::too_many_arguments)]
    fn nation_buy(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut [SellOffer],
        good: usize,
        want: f64,
        allow_debt: bool,
        bid_ceiling: Option<f64>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
        book: Option<&mut crate::game::pop::ShopBook>,
    ) -> (f64, f64) {
        let Some(coin) = market.principal() else { return (0.0, 0.0); };
        if want <= 0.0 {
            return (0.0, 0.0);
        }
        let deal_on = factuals.config.deal.enabled;
        let tick = factuals.config.market.price_tick;
        let price = market.price(good).max(0.01);
        let cap = bid_ceiling.filter(|c| c.is_finite() && *c > 0.0);
        let raw_bid = if deal_on { self.nation_bid(market, good) } else { price };
        let bid = match cap {
            Some(c) => raw_bid.min(c),
            None => raw_bid,
        };
        let power = self.buying_power(coin, allow_debt);
        let affordable = if bid > 0.0 { (power / bid).max(0.0) } else { 0.0 };
        let sought = want.min(affordable);

        let mut minted = 0.0;
        let mut bought = 0.0;
        let mut paid_total = 0.0;
        let mut still = want;
        let mut priced_out = false;
        let mut min_gap: Option<f64> = None;
        for offer in offers.iter_mut() {
            if still <= 1e-12 { break; }
            if offer.good != good || offer.amount <= 0.0 {
                continue;
            }
            let ask = if deal_on { market.deal_asks.get(&(offer.seller, good)).copied() } else { None };
            let pay = match ask {
                Some(ask) if ask > bid + 1e-12 => {
                    priced_out = true;
                    let gap = (ask - bid) / price;
                    min_gap = Some(min_gap.map_or(gap, |g: f64| g.min(gap)));
                    continue;
                }
                Some(ask) => crate::game::deal::meet_price(bid, ask, tick),
                None => price,
            };
            let before = sales.get(&(offer.seller, good)).map(|e| e.1).unwrap_or(0.0);
            let (take, m) = self.buy_from_offer(offer, good, still, pay, coin, allow_debt, pops, firms, sales);
            minted += m;
            if take > 0.0 {
                let after = sales.get(&(offer.seller, good)).map(|e| e.1).unwrap_or(0.0);
                paid_total += (after - before).max(0.0);
                bought += take;
                still -= take;
            }
        }
        // Unmet for bid stepping: affordable units it sought but did not get.
        // A shortfall only because the purse could not pay is not a reason to raise.
        let unmet = sought > 0.0 && bought + 1e-9 < sought;

        if let Some(book) = book {
            if sought > 0.0 {
                *book.sought.entry(good).or_insert(0.0) += sought;
                *book.wanted.entry(good).or_insert(0.0) += want;
            }
            if bought > 0.0 {
                *book.volume.entry(good).or_insert(0.0) += bought;
                *book.deal.traded_units.entry(good).or_insert(0.0) += bought;
                *book.deal.traded_value.entry(good).or_insert(0.0) += paid_total;
            }
            let unmet_sought = (sought - bought).max(0.0);
            if unmet_sought > 1e-9 {
                if priced_out {
                    let row = book.deal.priced_out.entry(good).or_insert((0.0, 0.0, 0));
                    row.0 += unmet_sought;
                    row.1 += bid;
                    row.2 += 1;
                }
                let row = book.deal.stand_in.entry(good).or_insert((0.0, 0));
                row.0 += bid;
                row.1 += 1;
            }
        }
        if deal_on {
            self.step_nation_bid(
                market,
                factuals,
                good,
                bid,
                unmet,
                if priced_out { min_gap } else { None },
                power,
                cap,
            );
        }
        (minted, bought)
    }

    /// Buys up to `still` units of `good` from `offer` at `price`,
    /// deducting stock from the seller's property and updating seller/market
    /// sales accounting. Never pays out coin if no valid seller receives it.
    /// Returns `(units_taken, coin_minted)`.
    fn buy_from_offer(
        &mut self,
        offer: &mut SellOffer,
        good: usize,
        still: f64,
        price: f64,
        coin: usize,
        allow_debt: bool,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    ) -> (f64, f64) {
        if offer.good != good || offer.amount <= 0.0 || still <= 0.0 || price <= 0.0 {
            return (0.0, 0.0);
        }
        // Check seller exists and how much unreserved stock it actually holds.
        let available = match offer.seller {
            Actor::Pop(id) => pops
                .iter()
                .find(|p| p.id == id)
                .and_then(|p| p.property.get(&good))
                .map(|row| (row.quantity - row.reserved).max(0.0))
                .unwrap_or(0.0),
            Actor::Firm(id) => firms
                .iter()
                .find(|f| f.id == id)
                .and_then(|f| f.property.get(&good))
                .map(|row| (row.quantity - row.reserve).max(0.0))
                .unwrap_or(0.0),
            _ => 0.0,
        };
        let mut take = still.min(offer.amount).min(available);
        if take <= 0.0 {
            return (0.0, 0.0);
        }
        let mut cost = take * price;
        let have = self.holding(coin);
        let mut minted = 0.0;
        if cost > have {
            if allow_debt {
                minted = self.print_debt_capped(coin, cost - have);
                let avail = have + minted;
                if avail <= 0.0 {
                    return (0.0, minted);
                }
                if cost > avail {
                    take = take.min(avail / price);
                    if take <= 0.0 {
                        return (0.0, minted);
                    }
                    cost = take * price;
                }
            } else {
                if have <= 0.0 {
                    return (0.0, 0.0);
                }
                take = take.min(have / price);
                if take <= 0.0 {
                    return (0.0, 0.0);
                }
                cost = take * price;
            }
        }
        let paid = self.pay_out(coin, cost);
        if paid <= 0.0 {
            return (0.0, minted);
        }
        match offer.seller {
            Actor::Pop(id) => {
                let pop = pops.iter_mut().find(|p| p.id == id).expect("seller checked");
                let row = pop.property.get_mut(&good).expect("seller row checked");
                row.spend_aged_first(take);
                row.quantity -= take;
                row.sold += take;
                debug_assert!(row.quantity + 1e-9 >= row.reserved);
                pop.receive_payment(coin, paid);
            }
            Actor::Firm(id) => {
                let firm = firms.iter_mut().find(|f| f.id == id).expect("seller checked");
                {
                    let row = firm.property.get_mut(&good).expect("seller row checked");
                    row.spend_aged_first(take);
                    row.quantity -= take;
                    row.sold += take;
                    debug_assert!(row.quantity + 1e-9 >= row.reserve);
                }
                firm.budget.sold_value += paid;
                firm.receive_good(coin, paid);
            }
            _ => unreachable!("seller kind checked"),
        }
        self.receive(good, take);
        self.last_day.goods_bought += paid;
        offer.amount = (offer.amount - take).max(0.0);
        let entry = sales.entry((offer.seller, good)).or_insert((0.0, 0.0));
        entry.0 += take;
        entry.1 += paid;
        (take, minted)
    }

    /// # Buy Admin Goods
    ///
    /// Buys bureaucracy and enforcement up to the day's need.
    /// Pays from treasury or prints debt if short. Goods land in
    /// this nation's property. Returns the coin minted via debt.
    pub fn buy_admin_goods(
        &mut self,
        market: &Market,
        offers: &mut Vec<SellOffer>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        households: f64,
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    ) -> f64 {
        self.buy_admin_goods_booked(market, &Factuals::new(), offers, pops, firms, households, sales, None)
    }

    /// Return- and cost-anchored per-unit bid ceiling for bureaucracy (111)
    /// and enforcement (112).
    ///
    /// Revenue-generating laws treat their return per unit of admin as a soft
    /// cap (capped at 75% so admin never consumes 100% of tax receipts), while
    /// negative-cost / spending laws exert downward cost pressure down to a
    /// modest operating floor so they can still function. Before first tax
    /// collection (Day-1 bootstrap), falls back to a safe 5.0 coin/unit cap.
    pub fn admin_bid_ceiling(&self, good: usize, households: f64) -> f64 {
        let base = (households / 100.0).max(0.0);
        let (total_b_need, total_e_need) = self.bureaucracy_needs(households);
        let good_total_need = if good == 111 {
            total_b_need.max(1e-6)
        } else {
            total_e_need.max(1e-6)
        };

        let mut rev_sum = 0.0;
        let mut tax_weight_sum = 0.0;
        let mut effective_tax_weight = 0.0;
        let mut spend_weight_sum = 0.0;
        for (idx, m) in self.modules.iter().enumerate() {
            let w = Self::module_admin_weight(m);
            if Self::is_revenue_tax(m) {
                tax_weight_sum += w;
                let eff = self
                    .module_stats
                    .get(idx)
                    .map(|st| st.effectiveness)
                    .unwrap_or(1.0)
                    .max(0.25);
                effective_tax_weight += w * eff;
                if let Some(st) = self.module_stats.get(idx) {
                    rev_sum += st.revenue_ema.max(0.0);
                }
            } else {
                spend_weight_sum += w;
            }
        }
        let total_weight = tax_weight_sum + spend_weight_sum;

        // Bootstrap fallback before first tax collection.
        if rev_sum <= 1e-6 && self.revenue_ema <= 1e-6 {
            return 5.0;
        }

        let tax_admin_need = if good == 111 {
            if effective_tax_weight > 0.0 {
                (base * effective_tax_weight).max(base * 0.25).max(1e-6)
            } else {
                0.0
            }
        } else if total_weight > 0.0 && effective_tax_weight > 0.0 {
            total_e_need * (effective_tax_weight / total_weight).min(1.0)
        } else {
            0.0
        };

        let soft_cap = if tax_admin_need > 1e-6 && rev_sum > 1e-6 {
            0.75 * (rev_sum / tax_admin_need)
        } else {
            0.75 * (self.revenue_ema.max(rev_sum) / good_total_need)
        };

        let spending_share = if total_weight > 0.0 {
            (spend_weight_sum / total_weight).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pressured = soft_cap * (1.0 - 0.35 * spending_share);
        let operating_floor = ((self.revenue_ema.max(rev_sum) / good_total_need) * 0.25).max(0.25);
        pressured.max(operating_floor).max(0.25)
    }

    /// [`Self::buy_admin_goods`] with the day's `factuals` and the day's
    /// `book`, so unmet, affordable admin demand is logged like other buys.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn buy_admin_goods_booked(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        households: f64,
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
        mut book: Option<&mut crate::game::pop::ShopBook>,
    ) -> f64 {
        if market.principal().is_none() { return 0.0; }
        let (bureaucracy, enforcement) = self.bureaucracy_needs(households);
        let mut minted = 0.0;
        // 111 bureaucracy, 112 enforcement
        for (good, need) in [(111usize, bureaucracy), (112, enforcement)] {
            if need <= 0.0 { continue; }
            let have = self.holding(good);
            let still = (need - have).max(0.0);
            if still <= 0.0 { continue; }
            let ceiling = self.admin_bid_ceiling(good, households);
            let (m, _) = self.nation_buy(
                market,
                factuals,
                offers,
                good,
                still,
                // Spend treasury coin on hand, but do not print new debt in a budgetary crisis.
                !self.in_budgetary_crisis(),
                Some(ceiling),
                pops,
                firms,
                sales,
                book.as_deref_mut(),
            );
            minted += m;
        }
        minted
    }

    /// # Join Institution
    ///
    /// Links `institution` to this nation and records the reverse
    /// pointer. Idempotent.
    pub fn join_institution(&mut self, institution: &mut crate::game::institution::Institution) {
        institution.nation_id = Some(self.id);
        if !self.institutions.contains(&institution.id) {
            self.institutions.push(institution.id);
        }
    }

    /// # Leave Institution
    ///
    /// Clears the link both ways.
    pub fn leave_institution(&mut self, institution: &mut crate::game::institution::Institution) {
        if institution.nation_id == Some(self.id) {
            institution.nation_id = None;
        }
        self.institutions.retain(|&id| id != institution.id);
    }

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
        let mult = if self.has_military_reform() { 1.15 } else { 1.0 };
        self.military.effective_size() * mult
    }

    pub fn update_military_ratings(&mut self) {
        let blades = self.holding(17);
        let armor = self.holding(116);
        let scale = if self.has_military_reform() { 1.15 } else { 1.0 };
        self.military.roll_ratings_scaled(blades, armor, scale);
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
        if wage_per_household <= 0.0 {
            return (0.0, 0.0);
        }
        let mut ids: Vec<usize> = pops.keys().copied().collect();
        ids.sort_unstable();
        let mut total_paid = 0.0;
        let mut minted = 0.0;
        for id in ids {
            let Some(pop) = pops.get_mut(&id) else { continue; };
            match pop.role {
                crate::game::pop::PopRole::Soldier => {
                    let due = pop.demographics.household.count.max(1.0) * wage_per_household;
                    let have = self.holding(coin);
                    if due > have && allow_debt {
                        minted += self.print_debt_capped(coin, due - have);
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
        (total_paid, minted)
    }

    /// # Buy Military Goods
    ///
    /// Buys blades, armor, and supplies up to one per soldier. Pays from treasury or prints debt.
    /// Returns the coin minted via debt.
    ///
    /// Buying only fills holdings. It never adds to `military.force` or
    /// `military.armor`; [`Self::update_military_ratings`] rolls those toward
    /// what the men and held gear support, so repeat buys cannot ratchet them.
    pub fn buy_military_goods(
        &mut self,
        market: &Market,
        offers: &mut Vec<SellOffer>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    ) -> f64 {
        self.buy_military_goods_booked(market, &Factuals::new(), offers, pops, firms, sales, None)
    }

    /// [`Self::buy_military_goods`] with the day's `factuals` and the day's
    /// `book`. Each good the army is short of is bid for at the nation's own
    /// bid, and the affordable units sought and left unmet are logged on
    /// `book`, so the market price and firm founding see government demand.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn buy_military_goods_booked(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
        mut book: Option<&mut crate::game::pop::ShopBook>,
    ) -> f64 {
        let Some(coin) = market.principal() else { return 0.0; };
        let need = self.military.size;
        if need <= 0.0 { return 0.0; }
        let (_, military_budget, _) = self.budget_envelope(coin);
        let mut minted = 0.0;
        // 17 blades (force 1), 116 armor (armor 1), 117 supplies
        for good in [17usize, 116, 117] {
            let have = self.holding(good);
            let still = (need - have).max(0.0);
            if still <= 0.0 { continue; }
            let ceiling = (((military_budget / 3.0) / still.max(0.1)).max(1.0) * 2.0)
                .min(military_budget.max(10.0));
            let (m, _) = self.nation_buy(
                market,
                factuals,
                offers,
                good,
                still,
                true,
                Some(ceiling),
                pops,
                firms,
                sales,
                book.as_deref_mut(),
            );
            minted += m;
        }
        minted
    }

    /// # Early Market Day
    ///
    /// Buy-first pass. For each buy-and-resell PublicProvision module
    /// (`owned_firm: None`), takes up to `target_units` from the posted
    /// offers, paying the sellers from treasury (or printing debt if
    /// `allow_debt`). The good lands in this nation's property for later
    /// resale. Returns the coin minted via debt.
    pub fn early_market_day(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
    ) -> f64 {
        self.early_market_day_booked(market, factuals, offers, pops, firms, sales, None)
    }

    /// [`Self::early_market_day`] logging each provision buy's affordable
    /// sought and unmet units on the day's `book`, like the military and
    /// admin buys. What the nation buys here it re-lists for resale, so the
    /// bought units stay on the posted book.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn early_market_day_booked(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        pops: &mut [crate::game::pop::Pop],
        firms: &mut [crate::game::firm::Firm],
        sales: &mut HashMap<(Actor, usize), (f64, f64)>,
        mut book: Option<&mut crate::game::pop::ShopBook>,
    ) -> f64 {
        let Some(coin) = market.principal() else { return 0.0; };
        let (_, _, subsidy_budget) = self.budget_envelope(coin);
        self.ensure_module_stats();
        let provisions: Vec<(usize, usize, f64, bool)> = self
            .modules
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| {
                let (g, t, _, d, owned) = m.public_provision()?;
                owned.is_none().then_some((idx, g, t, d))
            })
            .collect();
        let in_crisis = self.in_budgetary_crisis();
        // Enforce subsidy_budget whenever the nation has an active revenue baseline
        // or is in a budgetary crisis; on Day 1 before any revenue history exists,
        // fall back to unbounded (up to target * eff and buying_power).
        let budget_capped = self.revenue_ema > 0.0 || in_crisis;
        let mut rem_budget = if budget_capped {
            subsidy_budget.max(0.0)
        } else {
            f64::INFINITY
        };
        let mut minted = 0.0;
        for (mod_idx, good, target, allow_debt) in provisions {
            if target <= 0.0 { continue; }
            let eff = self
                .module_stats
                .get(mod_idx)
                .map_or(1.0, |s| s.effectiveness)
                .clamp(0.0, 1.0);
            let effective_target = target * eff;
            let still = (effective_target - self.holding(good)).max(0.0);
            if still > 0.0 && rem_budget > 1e-6 {
                let before_bought = self.last_day.goods_bought;
                let est_px = market.price(good).max(0.01);
                let ceiling = if rem_budget.is_finite() {
                    (rem_budget / still.max(1.0))
                        .max(est_px * 1.25)
                        .min(rem_budget)
                } else {
                    (est_px * 1.25).max(5.0)
                };
                let unit_px = if factuals.config.deal.enabled {
                    self.nation_bid(market, good).min(ceiling).max(est_px)
                } else {
                    est_px
                };
                let affordable_units = if rem_budget.is_finite() {
                    (rem_budget / unit_px).min(still)
                } else {
                    still
                };
                let eff_allow_debt = allow_debt && !in_crisis;
                if affordable_units > 1e-9 {
                    let (m, _) = self.nation_buy(
                        market,
                        factuals,
                        offers,
                        good,
                        affordable_units,
                        eff_allow_debt,
                        Some(ceiling),
                        pops,
                        firms,
                        sales,
                        book.as_deref_mut(),
                    );
                    let spent = (self.last_day.goods_bought - before_bought).max(0.0);
                    if rem_budget.is_finite() {
                        rem_budget = (rem_budget - spent).max(0.0);
                    }
                    if let Some(stats) = self.module_stats.get_mut(mod_idx) {
                        stats.today_cost += spent;
                    }
                    minted += m;
                }
            }
            let held = self.holding(good);
            if held > 0.0 {
                offers.push(SellOffer {
                    seller: crate::game::actor::Actor::Nation(self.id),
                    good,
                    amount: held,
                });
            }
        }
        minted
    }

    /// Authority cost to enact a brand-new law module.
    pub const IMPLEMENT_LAW_AUTHORITY_COST: f64 = 0.12;
    /// Authority cost to repeal an existing law module (cheaper than enacting).
    pub const REPEAL_LAW_AUTHORITY_COST: f64 = 0.06;
    /// Authority cost to tweak an existing law module's rate.
    pub const MODIFY_LAW_AUTHORITY_COST: f64 = 0.02;
    /// Authority cost to issue an instant/temporary [`DecreeKind`].
    pub const DECREE_AUTHORITY_COST: f64 = 0.08;

    /// Returns the day until which `key` is locked out from being re-enacted or
    /// repealed, if any.
    pub fn law_lockout_until(&self, key: &str) -> Option<u64> {
        self.law_lockouts.get(key).copied()
    }

    /// True if the law identified by `key` is currently within its soft lockout window.
    pub fn is_law_locked_out(&self, key: &str, day: u64) -> bool {
        self.law_lockouts.get(key).is_some_and(|&until| day < until)
    }

    fn set_law_lockout(&mut self, key: String, day: u64) {
        let span = (3.0 * self.law_review_cooldown() as f64).round() as u64;
        self.law_lockouts.insert(key, day.saturating_add(span));
    }

    /// True if the decree identified by `key` is currently within its anti-spam lockout.
    pub fn is_decree_locked_out(&self, key: &str, day: u64) -> bool {
        self.decree_lockouts.get(key).is_some_and(|&until| day < until)
    }

    /// True if a decree with `key` is currently active.
    pub fn has_active_decree(&self, key: &str) -> bool {
        self.active_decrees.iter().any(|d| d.kind.lockout_key() == key && d.days_remaining > 0)
    }

    /// True while [`DecreeKind::BureaucracyReform`] is active.
    pub fn has_bureaucracy_reform(&self) -> bool {
        self.has_active_decree("BureaucracyReform")
    }

    /// True while [`DecreeKind::MilitaryReform`] is active.
    pub fn has_military_reform(&self) -> bool {
        self.has_active_decree("MilitaryReform")
    }

    /// Issues a temporary or instant [`DecreeKind`], setting a shorter post-enactment
    /// review recess (half normal cooldown, minimum 10 days) and a 3-cycle per-decree
    /// anti-spam lockout. Returns `false` if the decree is already active or locked out.
    pub fn enact_decree(
        &mut self,
        day: u64,
        kind: DecreeKind,
        reason: String,
        households: f64,
    ) -> bool {
        let key = kind.lockout_key();
        if self.has_active_decree(key) || self.is_decree_locked_out(key, day) {
            return false;
        }
        let duration = match kind {
            DecreeKind::SpecialTax { .. } => 20,
            DecreeKind::GoodwillDisbursement => 1,
            DecreeKind::BureaucracyReform => 30,
            DecreeKind::MilitaryReform => 30,
        };
        let leg_delta = match kind {
            DecreeKind::SpecialTax { .. } => -0.02,
            DecreeKind::GoodwillDisbursement => 0.04,
            DecreeKind::BureaucracyReform | DecreeKind::MilitaryReform => 0.01,
        };
        let cooldown = self.law_review_cooldown();
        self.next_law_review_day = day.saturating_add((cooldown / 2).max(10));
        self.decree_lockouts.insert(key.to_string(), day.saturating_add(cooldown.saturating_mul(3)));
        self.active_decrees.push(ActiveDecree {
            kind,
            enacted_day: day,
            days_remaining: duration,
        });
        self.apply_law_change(day, LawAction::Decreed, kind.label(), reason, leg_delta, households);
        true
    }

    /// Ticks active temporary decrees once per day:
    /// - Collects daily coin-conserving [`DecreeKind::SpecialTax`] surcharges from pops.
    /// - Executes one-shot coin-conserving [`DecreeKind::GoodwillDisbursement`] payouts
    ///   (12% of surplus above `buffer_target`) and pop mood bumps.
    /// - Decrements `days_remaining` and drops expired decrees.
    ///
    /// Returns `(special_tax_collected, goodwill_disbursed)`.
    pub fn tick_decrees(
        &mut self,
        pops: &mut HashMap<usize, crate::game::pop::Pop>,
        coin: usize,
    ) -> (f64, f64) {
        if self.active_decrees.is_empty() {
            return (0.0, 0.0);
        }
        let mut special_tax_collected = 0.0;
        let mut goodwill_disbursed = 0.0;
        let mut pop_ids: Vec<usize> = pops.keys().copied().collect();
        pop_ids.sort_unstable();
        let compliance = self.legitimacy.clamp(0.2, 1.0);

        let kinds: Vec<DecreeKind> = self
            .active_decrees
            .iter()
            .filter(|d| d.days_remaining > 0)
            .map(|d| d.kind)
            .collect();

        for kind in kinds {
            match kind {
                DecreeKind::SpecialTax { rate } => {
                    let daily_rate = (rate.max(0.0) / 20.0) * compliance;
                    if daily_rate > 0.0 {
                        for &pid in &pop_ids {
                            let Some(pop) = pops.get_mut(&pid) else { continue; };
                            let cash = pop.holding(coin);
                            let owed = (cash * daily_rate).max(0.0);
                            if owed > 1e-12 {
                                let paid = pop.pay_up_to(coin, owed);
                                if paid > 0.0 {
                                    self.receive(coin, paid);
                                    special_tax_collected += paid;
                                }
                            }
                        }
                    }
                }
                DecreeKind::GoodwillDisbursement => {
                    let buffer_target =
                        (self.revenue_ema * self.personality.gov_buffer_days()).max(10.0);
                    let surplus = (self.holding(coin) - buffer_target).max(0.0);
                    let budget = (surplus * 0.12).min(self.holding(coin));
                    let total_hh: f64 = pop_ids
                        .iter()
                        .filter_map(|pid| pops.get(pid))
                        .map(|p| p.demographics.household.count.max(0.0))
                        .sum();
                    if budget > 1e-9 && total_hh > 0.0 {
                        for &pid in &pop_ids {
                            let Some(pop) = pops.get_mut(&pid) else { continue; };
                            let hh = pop.demographics.household.count.max(0.0);
                            if hh <= 0.0 {
                                continue;
                            }
                            let share = budget * (hh / total_hh);
                            let paid = self.pay_out(coin, share);
                            if paid > 0.0 {
                                pop.receive_payment(coin, paid);
                                goodwill_disbursed += paid;
                                pop.sentiment.apply_mods_simultaniously([
                                    crate::game::sentiment::SentimentMod::Flat {
                                        kind: crate::game::sentiment::SentimentKind::Happiness,
                                        delta: 0.03,
                                    },
                                    crate::game::sentiment::SentimentMod::Flat {
                                        kind: crate::game::sentiment::SentimentKind::Hope,
                                        delta: 0.03,
                                    },
                                    crate::game::sentiment::SentimentMod::Flat {
                                        kind: crate::game::sentiment::SentimentKind::Anger,
                                        delta: -0.03,
                                    },
                                ]);
                            }
                        }
                        self.legitimacy_push += 0.04;
                    }
                }
                DecreeKind::BureaucracyReform | DecreeKind::MilitaryReform => {}
            }
        }

        if special_tax_collected > 0.0 {
            self.last_day.tax_collected += special_tax_collected;
        }

        for d in &mut self.active_decrees {
            d.days_remaining = d.days_remaining.saturating_sub(1);
        }
        self.active_decrees.retain(|d| d.days_remaining > 0);
        (special_tax_collected, goodwill_disbursed)
    }

    /// Ensures [`Self::module_stats`] has the same length as [`Self::modules`].
    pub fn ensure_module_stats(&mut self) {
        if self.module_stats.len() < self.modules.len() {
            self.module_stats.resize_with(self.modules.len(), ModuleStats::default);
        } else if self.module_stats.len() > self.modules.len() {
            self.module_stats.truncate(self.modules.len());
        }
    }

    /// Appends `module` and a matching default [`ModuleStats`], unless it
    /// conflicts with a module already held, see [`Self::try_push_module`]; a
    /// conflicting module is dropped.
    pub fn push_module(&mut self, module: Module) {
        let _ = self.try_push_module(module);
    }

    /// Appends `module` and a matching default [`ModuleStats`], or refuses
    /// when [`Self::has_conflicting_trade_module`] says it cannot stand beside a
    /// module held. Returns whether it was added.
    pub fn try_push_module(&mut self, module: Module) -> bool {
        if self.has_conflicting_trade_module(&module) {
            return false;
        }
        self.ensure_module_stats();
        self.modules.push(module);
        self.module_stats.push(ModuleStats::default());
        true
    }

    /// Whether `candidate` conflicts with any module held, see
    /// [`conflicts_with_trade_module`].
    pub fn has_conflicting_trade_module(&self, candidate: &Module) -> bool {
        self.modules.iter().any(|held| conflicts_with_trade_module(held, candidate))
    }

    /// Removes the module and its stats at `idx`. Returns `None` if out of bounds.
    pub fn remove_module(&mut self, idx: usize) -> Option<Module> {
        self.ensure_module_stats();
        if idx >= self.modules.len() {
            return None;
        }
        self.module_stats.remove(idx);
        Some(self.modules.remove(idx))
    }

    /// Current administrative effectiveness (`0.0..=1.0`) of module `idx`.
    /// Defaults to `1.0` when stats have not yet been initialized.
    pub fn module_effectiveness(&self, idx: usize) -> f64 {
        self.module_stats
            .get(idx)
            .map(|s| s.effectiveness.clamp(0.0, 1.0))
            .unwrap_or(1.0)
    }

    fn record_pending_tax(&mut self, actor: Actor, module_idx: usize, owed: f64) {
        if owed > 0.0 {
            self.pending_by_module.entry(actor).or_default().push((module_idx, owed));
        }
    }

    /// Clears today's per-module revenue and cost accumulators at the start of a turn.
    pub fn reset_daily_module_stats(&mut self) {
        self.ensure_module_stats();
        for stats in &mut self.module_stats {
            stats.today_revenue = 0.0;
            stats.today_cost = 0.0;
        }
    }

    /// Credits market resale revenue from `sales` to buy-and-resell [`Module::PublicProvision`] modules.
    pub fn record_provision_sales(&mut self, sales: &HashMap<(Actor, usize), (f64, f64)>) {
        self.ensure_module_stats();
        let nation_actor = Actor::Nation(self.id);
        for (idx, module) in self.modules.iter().enumerate() {
            if let Some((good, _, _, _, None)) = module.public_provision() {
                if let Some(&(_, value)) = sales.get(&(nation_actor, good)) {
                    if value > 0.0 {
                        self.module_stats[idx].today_revenue += value;
                    }
                }
            }
        }
    }

    /// Updates rolling revenue/cost EMAs and increments `days_active` once per day.
    pub fn finalize_module_stats(&mut self) {
        self.ensure_module_stats();
        const ALPHA: f64 = 0.10;
        for stats in &mut self.module_stats {
            if stats.days_active == 0 {
                stats.revenue_ema = stats.today_revenue;
                stats.cost_ema = stats.today_cost;
            } else {
                stats.revenue_ema += ALPHA * (stats.today_revenue - stats.revenue_ema);
                stats.cost_ema += ALPHA * (stats.today_cost - stats.cost_ema);
            }
            stats.days_active += 1;
        }
    }

    /// Priority-based allocation of held bureaucracy (111) and enforcement (112)
    /// across active modules.
    ///
    /// Established positive-return revenue taxes are funded first (sorted by
    /// `net_ema / admin_weight` descending), so a newly enacted, bureaucracy-heavy
    /// low-return law cannot starve an established efficient tax line.
    pub fn allocate_admin_capacity(&mut self, households: f64, market: &Market) {
        self.ensure_module_stats();
        let len = self.modules.len();
        if len == 0 {
            return;
        }
        let base = (households / 100.0).max(0.0);
        let (_, total_enf_need) = self.bureaucracy_needs(households);
        let weights: Vec<f64> = self.modules.iter().map(Self::module_admin_weight).collect();
        let total_weight: f64 = weights.iter().copied().sum();
        let intv01 = (self.personality.intervention.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let revenue_tax_count = self.modules.iter().filter(|m| Self::is_revenue_tax(m)).count();
        let in_crisis = self.in_budgetary_crisis();

        // Build deterministic priority order: (tier, score, idx).
        // Higher tier and higher score come first; ties break by lower module index.
        //   Tier 4: established positive-return revenue taxes, or the nation's sole revenue tax
        //   Tier 3: untested revenue taxes (<10 days) or previously starved taxes (eff <= 0.10)
        //   Tier 2: non-revenue modules (PublicProvision, Ban, Charter) — lowered to tier 1 if
        //           sole revenue tax or budgetary crisis so spending never starves tax collection
        //   Tier 1: established revenue taxes that actually ran (eff > 0.10) and still lost money
        let mut order: Vec<(u8, f64, usize)> = (0..len)
            .map(|idx| {
                let w = weights[idx];
                if w <= 0.0 {
                    return (0u8, 0.0, idx);
                }
                let m = &self.modules[idx];
                let st = &self.module_stats[idx];
                if Self::is_revenue_tax(m) {
                    if revenue_tax_count == 1 {
                        (4u8, st.efficiency(w), idx)
                    } else if st.days_active >= 10 {
                        if st.net_ema() >= 0.0 {
                            (4u8, st.efficiency(w), idx)
                        } else if st.effectiveness <= 0.10 {
                            // Previously starved tax: keep above non-revenue modules so it can recover.
                            (3u8, 0.5, idx)
                        } else {
                            // Actually ran (>10% effective) and still lost money: demote below non-revenue.
                            (1u8, st.efficiency(w), idx)
                        }
                    } else {
                        (3u8, 0.5, idx)
                    }
                } else if revenue_tax_count == 1 || in_crisis {
                    (1u8, intv01, idx)
                } else {
                    (2u8, intv01, idx)
                }
            })
            .collect();
        order.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.2.cmp(&b.2))
        });

        // The ruler's informal court supplies a minimal baseline (0.25 * base)
        // when no formal bureaucracy/enforcement is held yet, preventing Day-1
        // bootstrap deadlock while never double-counting held admin goods.
        let mut held_b = self.holding(111).max(0.0);
        let mut held_e = self.holding(112).max(0.0);
        let mut rem_b = held_b.max(base * 0.25);
        let mut rem_e = held_e.max(base * 0.25);
        let b_price = market.price(111).max(0.0);
        let e_price = market.price(112).max(0.0);

        for (rank, &(_, _, idx)) in order.iter().enumerate() {
            let w = weights[idx];
            let need_b = base * w;
            let need_e = if total_weight > 0.0 {
                total_enf_need * (w / total_weight)
            } else {
                0.0
            };
            let b_alloc = need_b.min(rem_b).max(0.0);
            let e_alloc = need_e.min(rem_e).max(0.0);
            rem_b = (rem_b - b_alloc).max(0.0);
            rem_e = (rem_e - e_alloc).max(0.0);

            let paid_b = b_alloc.min(held_b);
            let paid_e = e_alloc.min(held_e);
            held_b = (held_b - paid_b).max(0.0);
            held_e = (held_e - paid_e).max(0.0);

            let b_ratio = if need_b > 1e-12 { (b_alloc / need_b).clamp(0.0, 1.0) } else { 1.0 };
            let e_ratio = if need_e > 1e-12 { (e_alloc / need_e).clamp(0.0, 1.0) } else { 1.0 };
            let reform_bonus = if w > 0.0 && self.has_bureaucracy_reform() { 0.10 } else { 0.0 };
            let stats = &mut self.module_stats[idx];
            stats.priority_rank = rank;
            stats.effectiveness = (b_ratio.min(e_ratio) + reform_bonus).clamp(0.0, 1.0);
            stats.today_cost += paid_b * b_price + paid_e * e_price;
        }
    }

    /// Smoothly dials [`Military::enforcement_share`] toward the nation's
    /// policing need by at most `±Military::MAX_ENFORCEMENT_STEP` (2%) per day.
    pub fn adjust_enforcement_share(&mut self, households: f64) {
        let held = self.holding(112).max(0.0);
        let (_, enforcement_need) = self.bureaucracy_needs(households);
        let total_need = (enforcement_need + self.enforcement_pressure).max(0.0);

        let agg01 = (self.personality.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let cen01 = (self.personality.centralization.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let floor = (0.30 - 0.15 * agg01 + 0.15 * cen01).clamp(0.15, 0.45);

        let enf_shortfall = if total_need > 1e-9 {
            ((total_need - held) / total_need).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let auth_shortfall = ((0.70 - self.authority.clamp(0.0, 1.0)) / 0.70).clamp(0.0, 1.0);
        let pressure = enf_shortfall.max(auth_shortfall);
        let target = if pressure > 0.0 {
            (floor + (1.0 - floor) * pressure).clamp(floor, 1.0)
        } else {
            floor
        };

        let cur = self.military.enforcement_share.clamp(0.0, 1.0);
        let delta = (target - cur).clamp(-Military::MAX_ENFORCEMENT_STEP, Military::MAX_ENFORCEMENT_STEP);
        self.military.enforcement_share = (cur + delta).clamp(0.0, 1.0);
    }

    fn apply_law_change(
        &mut self,
        day: u64,
        action: LawAction,
        summary: String,
        reason: String,
        leg_delta: f64,
        households: f64,
    ) {
        let (cost, pressure_scale) = match action {
            LawAction::Implemented => (Self::IMPLEMENT_LAW_AUTHORITY_COST, 0.50),
            LawAction::Repealed => (Self::REPEAL_LAW_AUTHORITY_COST, 0.25),
            LawAction::Modified => (Self::MODIFY_LAW_AUTHORITY_COST, 0.10),
            LawAction::Defaulted => (0.0, 0.0),
            LawAction::Decreed => (Self::DECREE_AUTHORITY_COST, 0.10),
        };
        let actual_cost = self.authority.clamp(0.0, cost);
        let base = (households / 100.0).max(1.0);
        self.authority = (self.authority - actual_cost).clamp(0.0, 1.0);
        self.enforcement_pressure += base * pressure_scale;
        self.legitimacy_push += leg_delta;
        self.law_history.push(LawChange {
            day,
            action,
            summary,
            authority_cost: actual_cost,
            reason,
        });
    }

    /// Days between autocratic law reviews.
    ///
    /// Normally `20..=50` days (shorter for high `personality.novelty`).
    /// During a Budgetary Crisis (either crisis flag active), the cooldown is
    /// cut in half with no peacetime minimum-days floor (down to `1` day).
    pub fn law_review_cooldown(&self) -> u64 {
        let nov01 = (self.personality.novelty.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let base = (50.0 - 30.0 * nov01).round().max(1.0) as u64;
        if self.in_budgetary_crisis() {
            (base / 2).max(1)
        } else {
            base.max(20)
        }
    }

    /// Periodic autocratic law review driven by personality, fiscal pressure,
    /// per-law efficiency, and public sentiment.
    ///
    /// - In a Budgetary Crisis (either crisis flag), the review cooldown is
    ///   halved (pulling forward any distant peacetime schedule) and the
    ///   peacetime minimum `days_active` floor is removed.
    /// - In Full Default (both crisis flags), authority triggers are dropped
    ///   for fiscal rescue actions: repealing spending laws (`PublicProvision`),
    ///   enacting revenue taxes, and modifying laws to fix the budget.
    ///
    /// Performs at most one action per review cycle, deducts tiered authority
    /// costs, and appends every change to [`Self::law_history`]. Returns `true`
    /// if a law was implemented, modified, or repealed.
    pub fn review_laws(
        &mut self,
        day: u64,
        avg_mood: f64,
        households: f64,
        market: &Market,
        factuals: &Factuals,
    ) -> bool {
        let in_crisis = self.in_budgetary_crisis();
        let in_default = self.in_full_default();
        let cooldown = self.law_review_cooldown();
        if in_crisis {
            // Pull a distant peacetime review schedule forward so the government
            // reacts promptly upon entering a crisis.
            let crisis_cap = day.saturating_add(cooldown);
            if self.next_law_review_day > crisis_cap {
                self.next_law_review_day = crisis_cap;
            }
        }
        if day < self.next_law_review_day {
            return false;
        }
        self.next_law_review_day = day.saturating_add(cooldown);

        self.ensure_module_stats();
        let coin = market.principal().unwrap_or(5);
        let buffer_target = (self.revenue_ema * self.personality.gov_buffer_days()).max(10.0);
        let treasury = self.holding(coin);
        let fiscal_stress = in_crisis || self.debt_brake < 0.90 || treasury < buffer_target * 0.5;
        let treasury_flush = !in_crisis && self.debt <= 1e-6 && treasury > buffer_target * 2.0;
        let revenue_tax_count = self.modules.iter().filter(|m| Self::is_revenue_tax(m)).count();
        let cen = self.personality.centralization.clamp(-1.0, 1.0);
        let intv = self.personality.intervention.clamp(-1.0, 1.0);
        let agg = self.personality.aggression.clamp(-1.0, 1.0);
        let shrink_bias = (-cen - intv - agg) / 3.0;

        let can_repeal_idx = |nation: &Nation, idx: usize| -> bool {
            let key = nation.modules[idx].lockout_key();
            if !nation.is_law_locked_out(&key, day) {
                return true;
            }
            // Exception: expense / non-revenue laws may still be repealed during a
            // budgetary crisis to resolve the deficit, but never bypass the lockout
            // to repeal a revenue tax.
            nation.in_budgetary_crisis() && !Self::is_revenue_tax(&nation.modules[idx])
        };

        // 0. Full Default emergency: repeal spending PublicProvision laws immediately
        //    with authority triggers waived.
        if in_default {
            if let Some(idx) = self
                .modules
                .iter()
                .position(|m| matches!(m, Module::PublicProvision { .. }))
                .or_else(|| self.modules.iter().position(|m| matches!(m, Module::Subvention { .. })))
            {
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(
                    day,
                    LawAction::Repealed,
                    summary,
                    "full default emergency spending repeal (authority trigger waived)".to_string(),
                    -0.02,
                    households,
                );
                return true;
            }
        }

        // 0b. Budgetary crisis expense repeal: lift lockout on expense / non-revenue
        //     laws (PublicProvision first, then other non-revenue modules with
        //     net_ema <= 0.0) so the state immediately cuts bleeding expenses.
        if in_crisis
            && self.modules.len() > 1
            && (in_default || self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + 0.05)
        {
            let expense_idx = self
                .modules
                .iter()
                .enumerate()
                .filter(|&(idx, m)| {
                    !Self::is_revenue_tax(m)
                        && (Self::is_provision_law(m)
                            || self.module_stats[idx].net_ema() <= 0.0)
                })
                .min_by(|&(ia, ma), &(ib, mb)| {
                    let prov_a = Self::is_provision_law(ma);
                    let prov_b = Self::is_provision_law(mb);
                    prov_b
                        .cmp(&prov_a)
                        .then_with(|| {
                            self.module_stats[ia]
                                .net_ema()
                                .partial_cmp(&self.module_stats[ib].net_ema())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| ia.cmp(&ib))
                })
                .map(|(idx, _)| idx);

            if let Some(idx) = expense_idx {
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(
                    day,
                    LawAction::Repealed,
                    summary,
                    "budgetary crisis expense repeal (lockout lifted)".to_string(),
                    -0.01,
                    households,
                );
                return true;
            }
        }

        // 1. Repeal a dud/starved established tax or relieve acute unrest.
        if self.modules.len() > 1
            && (in_default || self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + 0.05)
        {
            let dud_idx = self
                .modules
                .iter()
                .enumerate()
                .filter(|&(idx, m)| {
                    if !Self::is_revenue_tax(m) || revenue_tax_count <= 1 {
                        return false;
                    }
                    if !can_repeal_idx(self, idx) {
                        return false;
                    }
                    let st = &self.module_stats[idx];
                    // Always keep a 20-day floor for revenue taxes and require that
                    // the tax actually ran (effectiveness > 0.10) before calling it a
                    // negative-net-return dud, preventing crisis flip-flop loops.
                    st.days_active >= 20
                        && ((st.effectiveness > 0.10 && st.net_ema() < 0.0)
                            || (!in_crisis && st.effectiveness < 0.25))
                })
                .min_by(|&(ia, _), &(ib, _)| {
                    let sa = &self.module_stats[ia];
                    let sb = &self.module_stats[ib];
                    sa.net_ema()
                        .partial_cmp(&sb.net_ema())
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| sa.effectiveness.partial_cmp(&sb.effectiveness).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| ib.cmp(&ia))
                })
                .map(|(idx, _)| idx);

            if let Some(idx) = dud_idx {
                let st = self.module_stats[idx].clone();
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                let reason = if st.net_ema() < 0.0 {
                    format!("negative net return ({:+.2}/day)", st.net_ema())
                } else {
                    format!("admin starved ({:.0}% effective)", st.effectiveness * 100.0)
                };
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(day, LawAction::Repealed, summary, reason, 0.03, households);
                return true;
            }

            if !in_default && (self.legitimacy < 0.35 || avg_mood < 0.35) {
                let repeal_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|&(idx, m)| (!Self::is_revenue_tax(m) || revenue_tax_count > 1) && can_repeal_idx(self, idx))
                    .min_by(|&(ia, ma), &(ib, mb)| {
                        let ban_a = matches!(ma, Module::Ban { .. });
                        let ban_b = matches!(mb, Module::Ban { .. });
                        ban_b.cmp(&ban_a).then_with(|| {
                            self.module_stats[ia]
                                .net_ema()
                                .partial_cmp(&self.module_stats[ib].net_ema())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = repeal_idx {
                    let removed = self.remove_module(idx).expect("checked idx");
                    let summary = describe_module(&removed, factuals);
                    let reason = format!(
                        "low legitimacy/mood (leg {:.2}, mood {:.2})",
                        self.legitimacy, avg_mood
                    );
                    self.set_law_lockout(removed.lockout_key(), day);
                    self.apply_law_change(day, LawAction::Repealed, summary, reason, 0.04, households);
                    return true;
                }
            }

            // Small-state / libertarian pole: decentralizing, non-interventionist,
            // non-aggressive governments actively shrink the state when not under fiscal stress.
            if !in_default
                && !fiscal_stress
                && shrink_bias > 0.20
                && self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + 0.10
            {
                let shrink_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|&(idx, m)| (!Self::is_revenue_tax(m) || revenue_tax_count > 1) && can_repeal_idx(self, idx))
                    .max_by_key(|&(idx, m)| {
                        let prio: u8 = match m {
                            Module::Ban { .. } => 4,
                            Module::PublicProvision { .. } | Module::Tariff { .. } | Module::Subvention { .. } => 3,
                            Module::Vat { .. } | Module::WealthTax { .. } | Module::IncomeTax { .. } => 2,
                            _ => 1,
                        };
                        (prio, usize::MAX - idx)
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = shrink_idx {
                    let removed = self.remove_module(idx).expect("checked idx");
                    let summary = describe_module(&removed, factuals);
                    let reason = format!("small-state deregulation (shrink bias {:+.2})", shrink_bias);
                    self.set_law_lockout(removed.lockout_key(), day);
                    self.apply_law_change(day, LawAction::Repealed, summary, reason, 0.02, households);
                    return true;
                }
            }
        }

        // 2. Modify an existing tax rate up (fiscal stress) or down (flush/unpopular).
        //    In Full Default, authority and legitimacy gates are dropped so the
        //    government can adjust taxes immediately to salvage its budget.
        //    If fiscal stress persists after a sole tax has already been nudged up
        //    (e.g. SalesTax >= 14%), yield to Step 3 so the government diversifies
        //    its tax base instead of cranking a single narrow levy to 25%.
        let should_diversify_tax = fiscal_stress
            && revenue_tax_count == 1
            && (in_default || self.tax_load() + 0.03 <= self.tax_capacity(fiscal_stress))
            && (in_default
                || (self.authority >= Self::IMPLEMENT_LAW_AUTHORITY_COST + 0.15
                    && self.legitimacy >= 0.40))
            && self.modules.iter().any(|m| match m {
                Module::SalesTax { kind: TaxKind::Percent, rate: Price::Static(r), .. }
                | Module::Vat { rate: Price::Static(r) }
                | Module::IncomeTax { rate: Price::Static(r) } => *r >= 0.14 - 1e-9,
                Module::PollTax { rate: Price::Static(r), .. } => *r >= 0.25 - 1e-9,
                Module::WealthTax { rate: Price::Static(r), .. } => *r >= 0.02 - 1e-9,
                _ => false,
            });

        if in_default || self.authority >= Self::MODIFY_LAW_AUTHORITY_COST + 0.15 {
            if fiscal_stress && !should_diversify_tax && (in_default || self.legitimacy >= 0.45) {
                let best_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| tax_rate_can_step(m, true))
                    .max_by(|&(ia, ma), &(ib, mb)| {
                        let ea = self.module_stats[ia].efficiency(Self::module_admin_weight(ma));
                        let eb = self.module_stats[ib].efficiency(Self::module_admin_weight(mb));
                        ea.partial_cmp(&eb)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| ib.cmp(&ia))
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = best_idx {
                    if let Some(desc) = step_tax_rate(&mut self.modules[idx], true, factuals) {
                        let reason = if in_default {
                            format!(
                                "full default emergency tax hike (authority trigger waived, treasury {:.1})",
                                treasury
                            )
                        } else {
                            format!(
                                "fiscal stress (debt brake {:.0}%, treasury {:.1})",
                                self.debt_brake * 100.0,
                                treasury
                            )
                        };
                        self.apply_law_change(day, LawAction::Modified, desc, reason, -0.02, households);
                        return true;
                    }
                }
            } else if !fiscal_stress && (treasury_flush || self.legitimacy < 0.45 || avg_mood < 0.45) {
                let high_idx = self
                    .modules
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| tax_rate_can_step(m, false))
                    .max_by(|&(ia, ma), &(ib, mb)| {
                        let ra = tax_static_rate(ma).unwrap_or(0.0);
                        let rb = tax_static_rate(mb).unwrap_or(0.0);
                        ra.partial_cmp(&rb)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| ib.cmp(&ia))
                    })
                    .map(|(idx, _)| idx);
                if let Some(idx) = high_idx {
                    if let Some(desc) = step_tax_rate(&mut self.modules[idx], false, factuals) {
                        let reason = if treasury_flush {
                            format!("treasury surplus ({:.1})", treasury)
                        } else {
                            format!("ease tax burden (leg {:.2}, mood {:.2})", self.legitimacy, avg_mood)
                        };
                        self.apply_law_change(day, LawAction::Modified, desc, reason, 0.02, households);
                        return true;
                    }
                }
            }
        }

        // 3. Implement a new personality-spectrum law if capacity and authority allow.
        //    In Full Default, authority and legitimacy triggers are dropped for
        //    enacting revenue-raising taxes, while new spending laws are blocked.
        //    There is no fixed law count: new laws are gated by bureaucratic strain
        //    ([Self::admin_can_support]) and, for revenue taxes, by maximal taxation
        //    capacity ([Self::tax_capacity]); see [Self::law_fits_capacity].
        //    Small-state rulers still resist expanding once they hold a tax.
        let small_state_restraint =
            !in_default && !fiscal_stress && revenue_tax_count > 0 && shrink_bias > 0.20;

        if !small_state_restraint {
            let can_enact_tax = in_default
                || (self.authority >= Self::IMPLEMENT_LAW_AUTHORITY_COST + 0.15
                    && self.legitimacy >= 0.40);
            let can_enact_non_tax = !in_default
                && !fiscal_stress
                && self.debt_brake >= 0.90
                && self.authority >= Self::IMPLEMENT_LAW_AUTHORITY_COST + 0.15
                && self.legitimacy >= 0.40;
            let trade_imbalance = market.external.as_ref().map_or(0.0, |ext| ext.trade_imbalance);
            let trade_deficit = trade_imbalance > 0.2 && intv >= -0.35;
            let wants_tax = in_default
                || fiscal_stress
                || trade_deficit
                || revenue_tax_count < 2
                || cen > 0.15
                || intv > 0.15
                || agg > 0.15;

            let candidates: Vec<_> = self
                .score_law_candidates(
                    fiscal_stress,
                    in_default,
                    can_enact_tax && wants_tax,
                    can_enact_non_tax,
                    trade_imbalance,
                    factuals,
                )
                .into_iter()
                .filter(|c| {
                    (in_crisis && Self::is_revenue_tax(&c.0))
                        || !self.is_law_locked_out(&c.0.lockout_key(), day)
                })
                .filter(|c| self.law_fits_capacity(&c.0, in_default, fiscal_stress))
                .filter(|c| !self.has_conflicting_trade_module(&c.0))
                .collect();
            if let Some(best_score) = candidates
                .iter()
                .map(|c| c.3)
                .filter(|s| s.is_finite() && *s > 0.0)
                .reduce(f64::max)
            {
                let close: Vec<_> = candidates
                    .into_iter()
                    .filter(|c| c.3 >= best_score - 0.12 && c.3 > 0.0)
                    .collect();
                if !close.is_empty() {
                    let pick = ((day / 10) + self.law_history.len() as u64) as usize % close.len();
                    let (module, mut reason, leg_delta, _) = close.into_iter().nth(pick).unwrap();
                    if in_default {
                        reason = format!("full default emergency tax ({reason})");
                    }
                    let summary = describe_module(&module, factuals);
                    let key = module.lockout_key();
                    self.push_module(module);
                    self.set_law_lockout(key, day);
                    self.apply_law_change(day, LawAction::Implemented, summary, reason, leg_delta, households);
                    return true;
                }
            }
        }

        // 4. Personality drift repeal: prune laws that strongly clash with drifted personality.
        if self.modules.len() > 1
            && self.personality.novelty > 0.20
            && self.authority >= Self::REPEAL_LAW_AUTHORITY_COST + 0.15
        {
            let clash_idx = if self.personality.intervention < -0.35 {
                self.modules
                    .iter()
                    .enumerate()
                    .position(|(idx, m)| {
                        matches!(m, Module::PublicProvision { .. } | Module::Ban { .. } | Module::Tariff { .. } | Module::Subvention { .. })
                            && can_repeal_idx(self, idx)
                    })
            } else if self.personality.centralization < -0.45 && revenue_tax_count > 1 {
                self.modules
                    .iter()
                    .enumerate()
                    .position(|(idx, m)| {
                        matches!(m, Module::Vat { .. } | Module::IncomeTax { .. })
                            && can_repeal_idx(self, idx)
                    })
            } else {
                None
            };
            if let Some(idx) = clash_idx {
                let removed = self.remove_module(idx).expect("checked idx");
                let summary = describe_module(&removed, factuals);
                let reason = format!(
                    "personality drift (cen {:+.2}, intv {:+.2})",
                    self.personality.centralization, self.personality.intervention
                );
                self.set_law_lockout(removed.lockout_key(), day);
                self.apply_law_change(day, LawAction::Repealed, summary, reason, 0.01, households);
                return true;
            }
        }

        // 5. Decrees (instant / temporary laws) as a tactical tool or holding-pattern
        //    buffer when no structural law change was needed or available.
        if !in_default && self.authority >= Self::DECREE_AUTHORITY_COST + 0.12 {
            let (_, e_need) = self.bureaucracy_needs(households);
            // Base admin_strained on actual module effectiveness rather than decayed
            // end-of-day holding(111) (bureaucracy decays 100%/day).
            let admin_strained = self.module_stats.iter().any(|st| st.effectiveness < 0.70);
            let mil_strained = self.military.size > 0.0
                && (self.military.enforcement_share > 0.45
                    || (e_need > 0.0 && self.holding(112) < e_need * 0.80));
            let has_disbursement_surplus =
                !fiscal_stress && self.debt <= 1e-6 && treasury > buffer_target * 1.15;
            let very_flush =
                has_disbursement_surplus && treasury > buffer_target * 1.6;

            let mut decree_pick: Option<(DecreeKind, String)> = None;
            if fiscal_stress
                && !self.has_active_decree("SpecialTax")
                && !self.is_decree_locked_out("SpecialTax", day)
            {
                decree_pick = Some((
                    DecreeKind::SpecialTax { rate: 0.03 },
                    format!("temporary fiscal bridge (treasury {:.1})", treasury),
                ));
            } else if very_flush
                && !self.has_active_decree("GoodwillDisbursement")
                && !self.is_decree_locked_out("GoodwillDisbursement", day)
            {
                decree_pick = Some((
                    DecreeKind::GoodwillDisbursement,
                    format!("surplus goodwill payout (treasury {:.1})", treasury),
                ));
            } else if admin_strained
                && !self.has_active_decree("BureaucracyReform")
                && !self.is_decree_locked_out("BureaucracyReform", day)
            {
                decree_pick = Some((
                    DecreeKind::BureaucracyReform,
                    "ease administrative bottleneck".to_string(),
                ));
            } else if mil_strained
                && !self.has_active_decree("MilitaryReform")
                && !self.is_decree_locked_out("MilitaryReform", day)
            {
                decree_pick = Some((
                    DecreeKind::MilitaryReform,
                    "improve military & enforcement readiness".to_string(),
                ));
            } else if has_disbursement_surplus
                && !self.has_active_decree("GoodwillDisbursement")
                && !self.is_decree_locked_out("GoodwillDisbursement", day)
            {
                decree_pick = Some((
                    DecreeKind::GoodwillDisbursement,
                    format!("surplus goodwill payout (treasury {:.1})", treasury),
                ));
            }

            if let Some((kind, reason)) = decree_pick {
                if self.enact_decree(day, kind, reason, households) {
                    return true;
                }
            }
        }

        false
    }

    /// Scores candidate new laws across the personality spectrum.
    ///
    /// - Neutral / midpoint rulers (~0.0) have neutral taxes (`SalesTax`,
    ///   `PollTax`, `IncomeTax`) and modest buy-and-resell `PublicProvision`
    ///   open with close scores so they balance the budget and sample both
    ///   sides without diving into extreme laws.
    /// - Extreme laws (`Vat`, `WealthTax`, `Ban`, state-owned `PublicProvision`)
    ///   are soft-locked to their corresponding personality ranges.
    /// Returns `(module, reason, legitimacy_delta, score)`.
    fn score_law_candidates(
        &self,
        fiscal_stress: bool,
        in_default: bool,
        allow_tax: bool,
        allow_non_tax: bool,
        trade_imbalance: f64,
        factuals: &Factuals,
    ) -> Vec<(Module, String, f64, f64)> {
        let cen = self.personality.centralization.clamp(-1.0, 1.0);
        let intv = self.personality.intervention.clamp(-1.0, 1.0);
        let agg = self.personality.aggression.clamp(-1.0, 1.0);
        let stress_bonus = if fiscal_stress { 0.15 } else { 0.0 };
        let why = if fiscal_stress { "fiscal need" } else { "state policy" };
        let mut out: Vec<(Module, String, f64, f64)> = Vec::new();

        if allow_tax {
            let has_vat = self.modules.iter().any(|m| matches!(m, Module::Vat { .. }));
            let has_income = self.modules.iter().any(|m| matches!(m, Module::IncomeTax { .. }));
            let has_wealth = self.modules.iter().any(|m| matches!(m, Module::WealthTax { .. }));
            let has_poll = self.modules.iter().any(|m| matches!(m, Module::PollTax { .. }));
            let has_broad_sales = self.modules.iter().any(|m| {
                matches!(m, Module::SalesTax { target, .. } if target.goods.is_empty() && target.categories.is_empty())
            });

            if !has_broad_sales {
                let score = 0.55 + 0.10 * (1.0 - cen.abs()) + stress_bonus;
                out.push((
                    Module::SalesTax {
                        target: crate::game::module::GoodTarget::default(),
                        rate: Price::Static(0.05),
                        kind: TaxKind::Percent,
                        applies_to: AppliesTo::Both,
                        bureaucracy_cost: 0.0,
                    },
                    format!("{why} (general sales levy)"),
                    -0.03,
                    score,
                ));
            }
            if !has_poll {
                let score = 0.58 - 0.15 * cen + 0.10 * agg + stress_bonus;
                out.push((
                    Module::PollTax {
                        target: crate::game::household::HouseholdTarget::ADULT,
                        rate: Price::Static(0.10),
                        applies_to: AppliesTo::Pops,
                    },
                    format!("{why} (broad poll levy)"),
                    -0.03,
                    score,
                ));
            }
            if !has_income && (cen >= -0.25 || in_default) {
                let rate = if cen > 0.25 { 0.06 } else { 0.05 };
                let score = 0.56 + 0.35 * cen + stress_bonus;
                out.push((
                    Module::IncomeTax { rate: Price::Static(rate) },
                    format!("{why} (income levy, cen {cen:+.2})"),
                    -0.03,
                    score,
                ));
            }
            // VAT is soft-locked to centralizing governments (cen >= 0.15).
            if !has_vat && (cen >= 0.15 || (in_default && cen >= 0.0)) {
                let score = 0.45 + 0.70 * cen + stress_bonus;
                out.push((
                    Module::Vat { rate: Price::Static(0.06) },
                    format!("{why} (centralizing VAT, cen {cen:+.2})"),
                    -0.03,
                    score,
                ));
            }
            // A general import tariff, only when the world has an external market.
            // It is the protectionist law: interventionist, centralizing and
            // aggressive rulers favor it, and a free-market ruler scores it low
            // (and may repeal it later), but a fiscal need lifts it for anyone.
            let has_import_tariff = self
                .modules
                .iter()
                .any(|m| matches!(m, Module::Tariff { good: None, import: true, .. }));
            if factuals.external_market.is_some() && !has_import_tariff {
                // Persistent import coin drain (trade_imbalance > 0.2) lifts the
                // tariff score proportionally, allowing even moderate/neutral
                // rulers to respond to a severe trade deficit while still
                // respecting strongly free-trade rulers (intv < -0.35).
                let deficit_bonus = if trade_imbalance > 0.2 && intv >= -0.35 {
                    ((trade_imbalance - 0.2) / 0.8).clamp(0.0, 1.0) * 0.35
                } else {
                    0.0
                };
                let score = 0.40 + 0.45 * intv + 0.20 * cen + 0.10 * agg + stress_bonus + deficit_bonus;
                let reason = if deficit_bonus > 0.0 {
                    format!("{why} (trade deficit import tariff, imbalance {trade_imbalance:+.2}, intv {intv:+.2})")
                } else {
                    format!("{why} (protectionist import tariff, intv {intv:+.2}, cen {cen:+.2})")
                };
                out.push((
                    Module::Tariff { good: None, rate: 0.05, import: true, export: false },
                    reason,
                    -0.02,
                    score,
                ));
            }
            // WealthTax is soft-locked to interventionist governments (intv >= 0.10).
            if !has_wealth && intv >= 0.10 {
                let score = 0.42 + 0.65 * intv + 0.15 * cen + stress_bonus;
                out.push((
                    Module::WealthTax {
                        target: crate::game::module::GoodTarget::default(),
                        rate: Price::Static(0.01),
                        floor: 20.0,
                        applies_to: AppliesTo::Both,
                    },
                    format!("{why} (interventionist wealth levy, intv {intv:+.2})"),
                    -0.03,
                    score,
                ));
            }
        }

        if allow_non_tax {
            // Staple PublicProvision: neutral/moderate rulers use buy-and-resell
            // (owned_firm: None); centralizing + interventionist rulers create a
            // state-owned firm (owned_firm: Some(0), spawned by ensure_owned_firms).
            // TODO(future): allow centralizing + interventionist governments to
            // nationalize / take over an existing private firm instead of only
            // founding a new public firm.
            let state_owned = cen > 0.25 && intv > 0.25;
            if intv >= -0.10 {
                for candidate in [3usize, 1] {
                    if !factuals.goods.contains_key(&candidate) {
                        continue;
                    }
                    let already = self.modules.iter().any(|m| {
                        m.public_provision().is_some_and(|(g, _, _, _, _)| g == candidate)
                    });
                    if !already {
                        let (owned_firm, reason, score) = if state_owned {
                            (
                                Some(0usize),
                                format!("state-owned staple enterprise (cen {cen:+.2}, intv {intv:+.2})"),
                                0.60 + 0.40 * cen + 0.45 * intv,
                            )
                        } else {
                            (
                                None,
                                format!("staple market provision (intv {intv:+.2})"),
                                0.60 + 0.45 * intv,
                            )
                        };
                        out.push((
                            Module::PublicProvision {
                                good: candidate,
                                target_units: if state_owned { 1.0 } else { 0.0 },
                                pricing: PublicPricing::Margin(-0.15),
                                allow_debt: false,
                                owned_firm,
                            },
                            reason,
                            0.02,
                            score,
                        ));
                        break;
                    }
                }
            }

            // Moral/luxury Ban is strongly soft-locked to interventionist governments (intv >= 0.30).
            if intv >= 0.30 {
                const NON_ESSENTIAL: &[&str] = &["jewelry", "bronze_mirror", "beer"];
                for &name in NON_ESSENTIAL {
                    let Some((&good_id, _)) = factuals
                        .goods
                        .iter()
                        .filter(|(_, g)| g.name == name)
                        .min_by_key(|(id, _)| **id)
                    else {
                        continue;
                    };
                    let already_banned = self.modules.iter().any(|m| {
                        m.ban().is_some_and(|(t, _)| t.goods.contains(&good_id))
                    });
                    let directly_taxed = self.modules.iter().any(|m| {
                        m.sales_tax().is_some_and(|(t, _, _, _, _)| t.goods.contains(&good_id))
                    });
                    if !already_banned && !directly_taxed {
                        let score = 0.40 + 0.55 * intv + 0.15 * agg;
                        out.push((
                            Module::Ban {
                                target: crate::game::module::GoodTarget {
                                    goods: vec![good_id],
                                    ..Default::default()
                                },
                                bureaucracy_cost: 0.0,
                            },
                            format!("interventionist moral ban (intv {intv:+.2})"),
                            -0.02,
                            score,
                        ));
                        break;
                    }
                }
            }

            // Border subventions, only when the world has an external market.
            // They are spending laws, so they ride with the non-tax candidates
            // and the treasury pays them out of what it holds. An interventionist
            // ruler subsidizes imports of a staple good (food security) unless
            // the coin is already draining out; a centralizing, aggressive
            // (mercantilist) ruler subsidizes exports in general, and a persistent
            // deficit lifts that score since exports bring coin in.
            if factuals.external_market.is_some() {
                let draining = trade_imbalance > 0.2;
                if intv >= 0.10 && !draining {
                    for candidate in [3usize, 1] {
                        if !factuals.goods.contains_key(&candidate) {
                            continue;
                        }
                        let already = self.modules.iter().any(|m| {
                            m.subvention().is_some_and(|(g, _, i, _)| g == Some(candidate) && i)
                        });
                        if !already {
                            let score = 0.30 + 0.45 * intv;
                            out.push((
                                Module::Subvention { good: Some(candidate), rate: 0.10, import: true, export: false },
                                format!("staple import subvention (intv {intv:+.2})"),
                                0.02,
                                score,
                            ));
                            break;
                        }
                    }
                }
                let has_export_subvention = self
                    .modules
                    .iter()
                    .any(|m| matches!(m, Module::Subvention { good: None, export: true, .. }));
                if !has_export_subvention && cen > 0.15 && agg > 0.10 {
                    let deficit_bonus = if draining {
                        ((trade_imbalance - 0.2) / 0.8).clamp(0.0, 1.0) * 0.20
                    } else {
                        0.0
                    };
                    let score = 0.30 + 0.30 * agg + 0.20 * cen + deficit_bonus;
                    out.push((
                        Module::Subvention { good: None, rate: 0.05, import: false, export: true },
                        format!("mercantilist export subvention (cen {cen:+.2}, agg {agg:+.2})"),
                        0.02,
                        score,
                    ));
                }
            }
        }

        out
    }

    pub fn late_market_day(&self, market: &Market, factuals: &Factuals, offers: &[SellOffer]) {
        let _ = (self, market, factuals, offers);
    }
}


/// Picks a process in `factuals` that produces `good`.
/// Prefers non-subsistence, non-institution, non-labor processes (highest
/// complexity first, lowest id tie-breaker), falling back to the lowest-id
/// process outputting `good`. Returns `None` when no process outputs `good`.
fn pick_provision_process(factuals: &Factuals, good: usize) -> Option<usize> {
    let industrial = factuals
        .processes
        .values()
        .filter(|p| {
            !p.is_subsistence()
                && !p.is_institution()
                && !p.is_labor()
                && p.outputs.iter().any(|o| o.good == good)
        })
        .max_by(|a, b| {
            a.complexity
                .partial_cmp(&b.complexity)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.id.cmp(&a.id))
        })
        .map(|p| p.id);
    if industrial.is_some() {
        return industrial;
    }
    factuals
        .processes
        .values()
        .filter(|p| p.outputs.iter().any(|o| o.good == good))
        .map(|p| p.id)
        .min()
}

fn targeted_people(h: &crate::game::household::Household, target: crate::game::household::HouseholdTarget) -> f64 {
    use crate::game::household::HouseholdTarget;
    if target.contains(HouseholdTarget::HOUSEHOLD) {
        return h.count.max(0.0);
    }
    let ages = if target.intersects(HouseholdTarget::ANY_AGE) {
        target & HouseholdTarget::ANY_AGE
    } else {
        HouseholdTarget::ANY_AGE
    };
    let sexes = if target.intersects(HouseholdTarget::ANY_SEX) {
        target & HouseholdTarget::ANY_SEX
    } else {
        HouseholdTarget::ANY_SEX
    };
    let mut total = 0.0;
    let bands = [
        (HouseholdTarget::CHILD, h.child, h.child_mf),
        (HouseholdTarget::ADULT, h.adult, h.adult_mf),
        (HouseholdTarget::ELDER, h.elder, h.elder_mf),
    ];
    for (age, count, mf) in bands {
        if !ages.contains(age) { continue; }
        let male = count * (1.0 - mf);
        let female = count * mf;
        if sexes.contains(HouseholdTarget::MALE) { total += male; }
        if sexes.contains(HouseholdTarget::FEMALE) { total += female; }
    }
    total * h.count.max(0.0)
}


fn pop_wealth(pop: &crate::game::pop::Pop, market: &crate::game::market::Market, target: &crate::game::module::GoodTarget, factuals: &crate::game::factuals::Factuals) -> f64 {
    let mut value = 0.0;
    for (&good, row) in &pop.property {
        if good == crate::game::good::TIME || row.quantity == 0.0 { continue; }
        let categories = factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        if !target.matches(good, categories) { continue; }
        value += row.quantity * market.price(good);
    }
    for (&good, &qty) in pop.savings() {
        if good == crate::game::good::TIME || qty <= 0.0 { continue; }
        let categories = factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        if !target.matches(good, categories) { continue; }
        value += qty * market.price(good);
    }
    value
}

fn firm_wealth(firm: &crate::game::firm::Firm, market: &crate::game::market::Market, target: &crate::game::module::GoodTarget, factuals: &crate::game::factuals::Factuals) -> f64 {
    let mut value = 0.0;
    for (&good, row) in &firm.property {
        if good == crate::game::good::TIME || row.quantity == 0.0 { continue; }
        let categories = factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        if !target.matches(good, categories) { continue; }
        value += row.quantity * market.price(good);
    }
    value
}

fn good_label(factuals: &Factuals, good: usize) -> String {
    factuals
        .goods
        .get(&good)
        .map(|g| g.name.clone())
        .unwrap_or_else(|| format!("good #{good}"))
}

fn describe_module(module: &Module, factuals: &Factuals) -> String {
    match module {
        Module::SalesTax { target, rate, kind, .. } => {
            let scope = if !target.goods.is_empty() {
                target.goods.iter().map(|&g| good_label(factuals, g)).collect::<Vec<_>>().join(", ")
            } else if !target.categories.is_empty() {
                target.categories.join(", ")
            } else {
                "all goods".to_string()
            };
            let rate_str = match (rate, kind) {
                (Price::Static(v), TaxKind::Percent) => format!("{:.1}%", v * 100.0),
                (Price::Static(v), TaxKind::Flat) => format!("{v:.2}/u"),
                _ => "unit".to_string(),
            };
            format!("SalesTax ({scope}, {rate_str})")
        }
        Module::Vat { rate } => match rate {
            Price::Static(v) => format!("VAT ({:.1}%)", v * 100.0),
            _ => "VAT".to_string(),
        },
        Module::IncomeTax { rate } => match rate {
            Price::Static(v) => format!("IncomeTax ({:.1}%)", v * 100.0),
            _ => "IncomeTax".to_string(),
        },
        Module::WealthTax { rate, floor, .. } => match rate {
            Price::Static(v) => format!("WealthTax ({:.2}%, floor {floor:.0})", v * 100.0),
            _ => "WealthTax".to_string(),
        },
        Module::PollTax { rate, .. } => match rate {
            Price::Static(v) => format!("PollTax ({v:.2}/head)"),
            _ => "PollTax".to_string(),
        },
        Module::BabyTax { rate } => match rate {
            Price::Static(v) => format!("BabyTax ({v:.2}/birth)"),
            _ => "BabyTax".to_string(),
        },
        Module::PublicProvision { good, .. } => {
            format!("PublicProvision ({})", good_label(factuals, *good))
        }
        Module::Ban { target, .. } => {
            let scope = if !target.goods.is_empty() {
                target.goods.iter().map(|&g| good_label(factuals, g)).collect::<Vec<_>>().join(", ")
            } else if !target.categories.is_empty() {
                target.categories.join(", ")
            } else {
                "all goods".to_string()
            };
            format!("Ban ({scope})")
        }
        Module::Charter { .. } => "Charter".to_string(),
        Module::MonopolyCharter { .. } => "MonopolyCharter".to_string(),
        Module::Tariff { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_label(factuals, g));
            let dir = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Tariff ({scope}, {dir}, {:.1}%)", rate * 100.0)
        }
        Module::Subvention { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_label(factuals, g));
            let dir = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Subvention ({scope}, {dir}, {:.1}%)", rate * 100.0)
        }
        _ => "Module".to_string(),
    }
}

/// Whether two modules cannot stand together at the border.
///
/// A tariff takes coin on a good crossing the line and a subvention pays coin
/// on it, so a specific tariff and a specific subvention conflict when, and
/// only when, they name the same good and both hit the same direction, import
/// or export. An import tariff on bread bars an import subvention on bread but
/// not an export tariff or subvention on it. A blanket module (`good: None`)
/// conflicts with nothing, nor does any other pair of modules. Symmetric.
pub fn conflicts_with_trade_module(a: &Module, b: &Module) -> bool {
    let pair = |tariff: &Module, subvention: &Module| -> bool {
        let (Some((Some(g1), _, i1, e1)), Some((Some(g2), _, i2, e2))) = (tariff.tariff(), subvention.subvention()) else {
            return false;
        };
        g1 == g2 && ((i1 && i2) || (e1 && e2))
    };
    pair(a, b) || pair(b, a)
}

fn tax_static_rate(module: &Module) -> Option<f64> {
    match module {
        Module::SalesTax { rate: Price::Static(v), .. }
        | Module::Vat { rate: Price::Static(v) }
        | Module::IncomeTax { rate: Price::Static(v) }
        | Module::WealthTax { rate: Price::Static(v), .. }
        | Module::PollTax { rate: Price::Static(v), .. }
        | Module::BabyTax { rate: Price::Static(v) } => Some(*v),
        Module::Tariff { rate, .. } | Module::Subvention { rate, .. } => Some(*rate),
        _ => None,
    }
}

fn tax_rate_bounds(module: &Module) -> Option<(f64, f64, f64)> {
    // Returns (min_rate, max_rate, step).
    match module {
        Module::SalesTax { kind: TaxKind::Percent, .. }
        | Module::Vat { .. }
        | Module::IncomeTax { .. } => Some((0.02, 0.25, 0.02)),
        Module::WealthTax { .. } => Some((0.005, 0.05, 0.005)),
        Module::PollTax { .. } | Module::BabyTax { .. } => Some((0.05, 0.50, 0.05)),
        Module::Tariff { .. } | Module::Subvention { .. } => Some((0.02, 0.50, 0.02)),
        _ => None,
    }
}

fn tax_rate_can_step(module: &Module, up: bool) -> bool {
    // A subvention is spending, not a tax: the review never nudges it with the
    // tax rates (raising it under stress or lowering it to ease a burden would
    // both be wrong). It is enacted and repealed whole.
    if matches!(module, Module::Subvention { .. }) {
        return false;
    }
    let Some(cur) = tax_static_rate(module) else { return false; };
    let Some((min_r, max_r, _)) = tax_rate_bounds(module) else { return false; };
    if up { cur + 1e-9 < max_r } else { cur - 1e-9 > min_r }
}

fn step_tax_rate(module: &mut Module, up: bool, factuals: &Factuals) -> Option<String> {
    let (min_r, max_r, step) = tax_rate_bounds(module)?;
    let rate_slot = match module {
        Module::Tariff { rate, .. } | Module::Subvention { rate, .. } => rate,
        Module::SalesTax { rate: Price::Static(v), .. }
        | Module::Vat { rate: Price::Static(v) }
        | Module::IncomeTax { rate: Price::Static(v) }
        | Module::WealthTax { rate: Price::Static(v), .. }
        | Module::PollTax { rate: Price::Static(v), .. }
        | Module::BabyTax { rate: Price::Static(v) } => v,
        _ => return None,
    };
    let old = *rate_slot;
    let next = if up { (old + step).min(max_r) } else { (old - step).max(min_r) };
    if (next - old).abs() < 1e-9 {
        return None;
    }
    *rate_slot = next;
    Some(describe_module(module, factuals))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::module::{GoodTarget, Module, PublicPricing};

    #[test]
    fn good_target_matching() {
        let all = GoodTarget::default();
        assert!(all.matches(1, &[]));

        let or = GoodTarget {
            goods: vec![1],
            categories: vec!["vice".into()],
            require_categories: vec![],
        };
        assert!(or.matches(1, &[]));
        assert!(or.matches(2, &["vice".into()]));
        assert!(!or.matches(2, &[]));

        let and = GoodTarget {
            goods: vec![],
            categories: vec!["service".into()],
            require_categories: vec!["vice".into()],
        };
        assert!(and.matches(3, &["service".into(), "vice".into()]));
        assert!(!and.matches(3, &["service".into()]));
    }

    #[test]
    fn legitimacy_drift() {
        let mut n = Nation::new(1, "T");
        n.legitimacy = 0.4;
        n.drift_legitimacy(0.8);
        assert!(n.legitimacy > 0.4 && n.legitimacy < 0.8);
    }

    #[test]
    fn debt_interest_and_crises() {
        let mut n = Nation::new(1, "T");
        n.print_debt(0, 100.0);
        assert!((n.debt - 100.0).abs() < 1e-9);
        n.accrue_interest();
        assert!(n.debt > 100.0);
        // 5% / 50 days on 100 ≈ 0.1
        assert!((n.debt - 100.1).abs() < 0.01);
        n.check_crises(50.0, 0.01); // debt > gdp, interest > tax
        assert!(n.debt_crisis);
        assert!(n.interest_crisis);
        n.check_crises(200.0, 10.0);
        assert!(!n.debt_crisis);
        assert!(!n.interest_crisis);
    }

    #[test]
    fn poll_tax_counts_targeted() {
        use crate::game::household::HouseholdTarget;
        use crate::game::module::{Module, Price, AppliesTo};
        let mut n = Nation::new(1, "T");
        n.modules.push(Module::PollTax {
            target: HouseholdTarget::ADULT | HouseholdTarget::MALE,
            rate: Price::Static(1.0),
            applies_to: AppliesTo::Pops,
        });
        // Just check the helper path exists; full actor fill needs more setup.
        assert!(n.modules[0].poll_tax().is_some());
    }

    #[test]
    fn wealth_tax_respects_good_target() {
        use crate::game::module::{Module, Price, AppliesTo, GoodTarget};
        use crate::game::actors::Actors;
        use crate::game::market::Market;
        use crate::game::factuals::Factuals;
                use crate::game::pop_property::PopPRow;

        let mut nation = Nation::new(1, "T");
        nation.modules.push(Module::WealthTax {
            target: GoodTarget { goods: vec![1], categories: vec![], require_categories: vec![] },
            rate: Price::Static(0.1),
            floor: 0.0,
            applies_to: AppliesTo::Pops,
        });

        let mut pop = crate::game::pop::Pop::new(10);
        pop.property.insert(1, PopPRow { quantity: 10.0, ..PopPRow::default() });
        pop.property.insert(2, PopPRow { quantity: 20.0, ..PopPRow::default() });

        let mut actors = Actors::new();
        actors.pops.insert(10, pop);

        let mut market = Market::new(1);
        market.set_amv(1, 2.0);
        market.set_amv(2, 5.0);

        let factuals = Factuals::new();

        nation.fill_wealth_tax(&mut actors, &market, &factuals, 1.0);
        // Only good 1: 10 * 2.0 * 0.1 = 2.0. Good 2 is ignored.
        let tax = actors.pops[&10].pending_tax;
        assert!((tax - 2.0).abs() < 1e-9, "expected 2.0, got {tax}");
    }

    #[test]
    fn legitimacy_target_from_mood() {
        use crate::game::actors::Actors;
        let mut actors = Actors::new();
        let mut pop = crate::game::pop::Pop::new(1);
        // Force content: no happiness, no anger → 0.75
        // Sentiment starts normalized; we just check the method runs
        // and stays in range.
        actors.pops.insert(1, pop);
        let nation = Nation::new(1, "T");
        let t = nation.legitimacy_target(&actors);
        assert!(t >= 0.0 && t <= 1.0);
        // Empty → 0.75
        let empty = Actors::new();
        assert!((nation.legitimacy_target(&empty) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn public_provision_helper() {
        let m = Module::PublicProvision {
            good: 7,
            target_units: 5.0,
            pricing: PublicPricing::Margin(0.1),
            allow_debt: false,
            owned_firm: None,
        };
        let (g, t, p, d, o) = m.public_provision().unwrap();
        assert_eq!(g, 7);
        assert_eq!(t, 5.0);
        assert!(matches!(p, PublicPricing::Margin(m) if (*m - 0.1).abs() < 1e-9));
        assert!(!d);
        assert!(o.is_none());
    }

    #[test]
    fn early_buy_and_firm_creation() {
        use crate::game::pop::SellOffer;
        use crate::game::market::Market;
        use crate::game::factuals::Factuals;
        use std::collections::HashMap;

        let mut nation = Nation::new(1, "Test");
        nation.modules.push(Module::PublicProvision {
            good: 1,
            target_units: 4.0,
            pricing: PublicPricing::Free,
            allow_debt: true,
            owned_firm: None,
        });
        nation.receive(0, 100.0); // coin

        let mut market = Market::new(1);
        market.currencies.push(0);
        // minimal price
        market.goods.insert(1, crate::game::market::MarketGood::default());

        let mut pop10 = crate::game::pop::Pop::new(10);
        pop10.property.insert(1, crate::game::pop_property::PopPRow { quantity: 5.0, ..Default::default() });
        let mut pop11 = crate::game::pop::Pop::new(11);
        pop11.property.insert(1, crate::game::pop_property::PopPRow { quantity: 3.0, ..Default::default() });
        let mut pops = vec![pop10, pop11];
        let mut offers = vec![
            SellOffer { seller: crate::game::actor::Actor::Pop(10), good: 1, amount: 5.0 },
            SellOffer { seller: crate::game::actor::Actor::Pop(11), good: 1, amount: 3.0 },
        ];
        let factuals = Factuals::new();
        let mut sales = HashMap::new();

        nation.early_market_day(&market, &factuals, &mut offers, &mut pops, &mut [], &mut sales);
        assert!((nation.holding(1) - 4.0).abs() < 1e-9, "nation should have bought 4 units");
        assert!((pops[0].holding(1) - 1.0).abs() < 1e-9, "seller stock should be deducted");
        assert!(offers.iter().any(|o| matches!(o.seller, crate::game::actor::Actor::Nation(1))));

        // Buy-and-resell (owned_firm: None) must NOT spawn a firm.
        let mut factuals = Factuals::new();
        let mut proc = crate::game::process::Process::new(42, "make grain", 0);
        proc.outputs.push(crate::game::process::ProcessOutput::new(1, 1.0, false));
        factuals.processes.insert(42, proc);
        let mut firms_map = HashMap::new();
        let mut next = 100;
        nation.ensure_owned_firms(&mut factuals, &mut market, &mut firms_map, &mut next);
        assert!(firms_map.is_empty(), "buy-and-resell module should not spawn a firm");

        // Owned-firm mode (owned_firm: Some(0)) spawns a firm with the actual process id.
        nation.modules.push(Module::PublicProvision {
            good: 1,
            target_units: 4.0,
            pricing: PublicPricing::Free,
            allow_debt: true,
            owned_firm: Some(0),
        });
        nation.ensure_owned_firms(&mut factuals, &mut market, &mut firms_map, &mut next);
        assert_eq!(firms_map.len(), 1);
        let created = firms_map.get(&100).expect("firm 100 created");
        assert_eq!(created.strategy.lines[0].process, 42);
        assert!(market.firms.contains(&100));
        assert!(market.ownership.iter().any(|r| r.subject == crate::game::market::OwnershipSubject::Firm(100) && r.holder == Actor::Nation(1)));
    }

    #[test]
    fn early_buys_deduct_seller_stock_and_do_not_duplicate() {
        use crate::game::firm::FirmPRow;
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;

        let coin = 0usize;
        let grain = 1usize;
        let bureaucracy = 111usize;
        let blades = 17usize;

        let mut nation = Nation::new(1, "Test");
        nation.receive(coin, 500.0);
        nation.modules.push(Module::PublicProvision {
            good: grain,
            target_units: 6.0,
            pricing: PublicPricing::Competitive,
            allow_debt: false,
            owned_firm: None,
        });
        nation.military.size = 3.0;

        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(grain, 2.0);
        market.set_amv(bureaucracy, 5.0);
        market.set_amv(blades, 4.0);

        // Pop 10 holds only 4 grain, even though the offer over-states 6.
        let mut pop10 = crate::game::pop::Pop::new(10);
        pop10.property.insert(grain, PopPRow { quantity: 4.0, ..Default::default() });
        pop10.property.insert(bureaucracy, PopPRow { quantity: 5.0, ..Default::default() });

        // Firm 20 holds 5 blades.
        let mut firm20 = crate::game::firm::Firm::new(20, "Smithy".to_string());
        firm20.property.insert(blades, FirmPRow { quantity: 5.0, ..Default::default() });

        let mut pops = vec![pop10];
        let mut firms = vec![firm20];
        let mut offers = vec![
            SellOffer { seller: Actor::Pop(10), good: grain, amount: 6.0 },
            SellOffer { seller: Actor::Pop(10), good: bureaucracy, amount: 5.0 },
            SellOffer { seller: Actor::Firm(20), good: blades, amount: 5.0 },
        ];
        let factuals = Factuals::new();
        let mut sales = HashMap::new();

        // 1. early_market_day clamps to pop's actual 4 units and deducts them.
        nation.early_market_day(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales);
        assert!((nation.holding(grain) - 4.0).abs() < 1e-9);
        assert!((pops[0].holding(grain) - 0.0).abs() < 1e-9);
        assert!((pops[0].property[&grain].sold - 4.0).abs() < 1e-9);
        assert!((sales[&(Actor::Pop(10), grain)].0 - 4.0).abs() < 1e-9);

        // 2. buy_admin_goods deducts bureaucracy from pop 10.
        let b_before = pops[0].holding(bureaucracy) + nation.holding(bureaucracy);
        nation.buy_admin_goods(&market, &mut offers, &mut pops, &mut firms, 200.0, &mut sales);
        let b_after = pops[0].holding(bureaucracy) + nation.holding(bureaucracy);
        assert!(nation.holding(bureaucracy) > 0.0);
        assert!((b_before - b_after).abs() < 1e-9, "bureaucracy must be conserved");

        // 3. buy_military_goods deducts blades from firm 20 and updates sold_value.
        let m_before = firms[0].holding(blades) + nation.holding(blades);
        nation.buy_military_goods(&market, &mut offers, &mut pops, &mut firms, &mut sales);
        let m_after = firms[0].holding(blades) + nation.holding(blades);
        assert!((nation.holding(blades) - 3.0).abs() < 1e-9);
        assert!((firms[0].holding(blades) - 2.0).abs() < 1e-9);
        assert!((m_before - m_after).abs() < 1e-9, "blades must be conserved");
        assert!((firms[0].property[&blades].sold - 3.0).abs() < 1e-9);
        assert!((firms[0].budget.sold_value - 12.0).abs() < 1e-9);
        assert!((sales[&(Actor::Firm(20), blades)].0 - 3.0).abs() < 1e-9);
    }

    #[test]
    fn collect_taxes_clears_pending_tax_without_snowballing() {
        use crate::game::actors::Actors;
        use crate::game::firm::FirmPRow;
        use crate::game::pop_property::PopPRow;

        let coin = 0usize;
        let mut nation = Nation::new(1, "Test");
        nation.legitimacy = 0.5;
        nation.ruler = None;

        let mut pop = crate::game::pop::Pop::new(10);
        pop.property.insert(coin, PopPRow::new(100.0));
        pop.pending_tax = 10.0;

        let mut firm = crate::game::firm::Firm::new(20, "Shop".to_string());
        firm.property.insert(coin, FirmPRow { quantity: 2.0, ..Default::default() });
        firm.pending_tax = 10.0;

        let mut actors = Actors::new();
        actors.pops.insert(10, pop);
        actors.firms.insert(20, firm);

        // Compliance 0.5 => pop owes 5 (pays 5), firm owes 5 (can only pay 2).
        let collected = nation.collect_taxes(coin, &mut actors);
        assert!((collected - 7.0).abs() < 1e-9);
        assert_eq!(actors.pops[&10].pending_tax, 0.0, "dodged tax must not carry over");
        assert_eq!(actors.firms[&20].pending_tax, 0.0, "unpaid shortfall must not carry over");

        // Second collection with no new tax filled must collect 0.
        let second = nation.collect_taxes(coin, &mut actors);
        assert_eq!(second, 0.0);
    }

    #[test]
    fn missing_ruler_and_invalid_seller_do_not_destroy_coin() {
        use crate::game::actors::Actors;
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;

        let coin = 0usize;
        let mut nation = Nation::new(1, "Test");
        nation.legitimacy = 1.0;
        nation.ruler = Some(999); // does not exist
        nation.ruler_share = 0.25;

        let mut pop = crate::game::pop::Pop::new(10);
        pop.property.insert(coin, PopPRow::new(50.0));
        pop.pending_tax = 20.0;

        let mut actors = Actors::new();
        actors.pops.insert(10, pop);

        let collected = nation.collect_taxes(coin, &mut actors);
        assert!((collected - 20.0).abs() < 1e-9);
        assert!((nation.holding(coin) - 20.0).abs() < 1e-9, "missing ruler must not destroy coin");

        // Early buys against an unsupported or missing seller must not spend coin or mint debt.
        nation.modules.push(Module::PublicProvision {
            good: 1,
            target_units: 5.0,
            pricing: PublicPricing::Competitive,
            allow_debt: true,
            owned_firm: None,
        });
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(1, 10.0);
        let mut offers = vec![
            SellOffer { seller: Actor::Institution(5), good: 1, amount: 5.0 },
            SellOffer { seller: Actor::Pop(999), good: 1, amount: 5.0 },
        ];
        let mut sales = HashMap::new();
        let minted = nation.early_market_day(&market, &Factuals::new(), &mut offers, &mut [], &mut [], &mut sales);
        assert_eq!(minted, 0.0);
        assert_eq!(nation.debt, 0.0);
        assert!((nation.holding(coin) - 20.0).abs() < 1e-9);
        assert_eq!(nation.holding(1), 0.0);
    }

    #[test]
    fn nation_property_decays_by_good_decay_rate() {
        let mut factuals = Factuals::new();
        for (id, name, rate) in [
            (111usize, "bureaucracy", 1.0),
            (116, "armor", 0.01),
            (1, "grain", 0.0),
        ] {
            factuals.goods.insert(
                id,
                crate::game::good::Good {
                    id,
                    name: name.into(),
                    class: None,
                    decay_rate: rate,
                    wear_rate: 0.0,
                    decay_result: HashMap::new(),
                    mass: 1.0,
                    volume: 0.0,
                    tags: Default::default(),
                    categories: vec![],
                },
            );
        }
        let mut nation = Nation::new(1, "Test");
        nation.receive(111, 10.0);
        nation.receive(116, 100.0);
        nation.receive(1, 50.0);

        let decayed = nation.decay_goods(&factuals);
        assert_eq!(nation.holding(111), 0.0, "bureaucracy with decay 1.0 must vanish");
        assert!((decayed[&111] - 10.0).abs() < 1e-9);
        assert!((nation.holding(116) - 99.0).abs() < 1e-9, "armor with decay 0.01 loses 1%");
        assert!((decayed[&116] - 1.0).abs() < 1e-9);
        assert!((nation.holding(1) - 50.0).abs() < 1e-9, "non-decaying good stays intact");
        assert!(!decayed.contains_key(&1));
    }

    #[test]
    fn authority_target_depends_on_enforcement_held() {
        let mut nation = Nation::new(1, "Test");
        nation.legitimacy = 1.0; // enforcement_need for 100 households = 1.0

        assert!((nation.authority_target(100.0) - 0.0).abs() < 1e-9, "no enforcement => 0.0");
        nation.receive(112, 0.5);
        assert!((nation.authority_target(100.0) - 0.5).abs() < 1e-9, "half enforcement => 0.5");
        nation.receive(112, 1.5); // total 2.0
        assert!((nation.authority_target(100.0) - 1.0).abs() < 1e-9, "surplus enforcement clamps to 1.0");
        assert!((nation.authority_target(0.0) - 1.0).abs() < 1e-9, "zero need => 1.0");
    }

    #[test]
    fn wealth_tax_includes_pop_savings_and_baby_tax_clears_live_births() {
        use crate::game::actors::Actors;
        use crate::game::pop_property::PopPRow;

        let coin = 1usize;
        let mut nation = Nation::new(1, "Test");
        nation.modules.push(Module::WealthTax {
            target: GoodTarget::default(),
            rate: Price::Static(0.1),
            floor: 0.0,
            applies_to: AppliesTo::Pops,
        });
        nation.modules.push(Module::BabyTax {
            rate: Price::Static(2.0),
        });

        let mut pop = crate::game::pop::Pop::new(10);
        pop.demographics.household.count = 4.0;
        pop.demographics.household.live_births = 0.5;
        pop.property.insert(coin, PopPRow::new(30.0));
        pop.move_to_savings(coin, 20.0); // 10 in property, 20 in savings => 30 total

        let mut actors = Actors::new();
        actors.pops.insert(10, pop);

        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(coin, 1.0);
        let factuals = Factuals::new();

        // WealthTax must tax all 30 coin (property + savings) => 3.0.
        nation.fill_wealth_tax(&mut actors, &market, &factuals, 1.0);
        assert!((actors.pops[&10].pending_tax - 3.0).abs() < 1e-9, "wealth tax must include savings");

        // BabyTax taxes 0.5 * 4.0 * 2.0 = 4.0 and clears live_births so it cannot double-tax.
        actors.pops.get_mut(&10).unwrap().pending_tax = 0.0;
        nation.fill_baby_tax(&mut actors, 1.0);
        assert!((actors.pops[&10].pending_tax - 4.0).abs() < 1e-9);
        assert_eq!(actors.pops[&10].demographics.household.live_births, 0.0);

        // Second call must add nothing.
        nation.fill_baby_tax(&mut actors, 1.0);
        assert!((actors.pops[&10].pending_tax - 4.0).abs() < 1e-9);
    }

    #[test]
    fn is_chartered_detects_charter_even_when_firm_zero_is_holder() {
        let mut nation = Nation::new(1, "Test");
        nation.modules.push(Module::MonopolyCharter {
            target: GoodTarget {
                goods: vec![50],
                ..Default::default()
            },
            holder: Actor::Firm(0),
        });
        assert!(nation.may_sell(Actor::Firm(0), 50, &[]));
        assert!(nation.is_chartered(50, &[]), "must report chartered even when Firm(0) is the holder");
        assert!(!nation.is_chartered(51, &[]));
    }

    /// `data/world` plus the firm tester's goods and processes, the way the
    /// visualizer loads its scenario. Armor and military supplies are made
    /// by industrial recipes that hire firm-tester labor.
    fn world_with_firm_tester() -> Factuals {
        let mut factuals = Factuals::load_from_path(std::path::Path::new("data/world"))
            .expect("data/world loads cleanly");
        let extra_goods = crate::game::good::Good::load_from_path(
            std::path::Path::new("data/firm_tester/goods.toml"),
        )
        .expect("firm_tester goods load");
        for (id, good) in extra_goods {
            assert!(!factuals.goods.contains_key(&id), "good id {id} collides");
            factuals.goods.insert(id, good);
        }
        let extra_processes = crate::game::process::Process::load_from_path(
            std::path::Path::new("data/firm_tester/processes.toml"),
            &factuals.goods,
        )
        .expect("firm_tester processes load against world + firm_tester goods");
        for (id, process) in extra_processes {
            assert!(!factuals.processes.contains_key(&id), "process id {id} collides");
            factuals.processes.insert(id, process);
        }
        factuals
    }

    #[test]
    fn world_data_has_processes_for_armor_and_military_supplies() {
        // The labor goods live in data/firm_tester, so the recipes do too.
        let world = Factuals::load_from_path(std::path::Path::new("data/world"))
            .expect("data/world loads cleanly");
        assert!(world.goods.contains_key(&116) && world.goods.contains_key(&117));

        let factuals = world_with_firm_tester();
        let armor = factuals.processes.get(&126).expect("process 126 (make armor) exists");
        assert!(armor.outputs.iter().any(|o| o.good == 116));
        assert!(armor.is_valid());

        let supplies = factuals.processes.get(&127).expect("process 127 (make military_supplies) exists");
        assert!(supplies.outputs.iter().any(|o| o.good == 117));
        assert!(supplies.is_valid());
    }

    #[test]
    fn armor_and_military_supplies_are_industrial_and_valid() {
        let factuals = world_with_firm_tester();

        // New firms and new firm lines only take industrial processes, see
        // `found_firm` and the firm line candidates in `playstate::found`.
        // A firm has no time of its own, so each hires a labor good.
        // 65 smith_labor, 52 kitchen_labor, 0 time.
        for (id, output, labor) in [(126usize, 116usize, 65usize), (127, 117, 52)] {
            let process = factuals.processes.get(&id).unwrap_or_else(|| panic!("process {id} exists"));
            assert!(
                process
                    .process_tags
                    .iter()
                    .any(|tag| matches!(tag, crate::game::process::ProcessTag::Industrial)),
                "{} must be industrial so firms can make it",
                process.name
            );
            assert!(process.outputs.first().is_some_and(|o| o.good == output));
            assert!(process.is_valid(), "{} must be valid", process.name);
            assert!(!process.is_craft(), "{} is industrial, so no pop craft", process.name);
            assert!(factuals.tech_tree.is_process_open(process, &[]), "{} is open at the start", process.name);
            let inputs = process.requirements();
            assert!(
                inputs.iter().any(|input| input.good == labor),
                "{} must hire {}",
                process.name,
                factuals.goods[&labor].name
            );
            assert!(
                inputs.iter().all(|input| input.good != 0) && process.required_time() == 0.0,
                "{} must not spend pop time",
                process.name
            );
        }
    }

    #[test]
    fn world_and_firm_tester_have_no_id_collisions() {
        let mut factuals = Factuals::load_from_path(std::path::Path::new("data/world"))
            .expect("data/world loads cleanly");
        let extra_goods = crate::game::good::Good::load_from_path(
            std::path::Path::new("data/firm_tester/goods.toml"),
        )
        .expect("firm_tester goods load");
        for (id, good) in extra_goods {
            assert!(
                !factuals.goods.contains_key(&id),
                "firm_tester good id {id} ({}) collides with data/world good ({})",
                good.name,
                factuals.goods[&id].name
            );
            factuals.goods.insert(id, good);
        }
        let extra_processes = crate::game::process::Process::load_from_path(
            std::path::Path::new("data/firm_tester/processes.toml"),
            &factuals.goods,
        )
        .expect("firm_tester processes load");
        for (id, proc) in extra_processes {
            assert!(
                !factuals.processes.contains_key(&id),
                "firm_tester process id {id} ({}) collides with data/world process ({})",
                proc.name,
                factuals.processes[&id].name
            );
        }
    }

    #[test]
    fn nation_new_defaults_legitimacy_to_half() {
        let n = Nation::new(1, "Test");
        assert!((n.legitimacy - 0.5).abs() < 1e-9);
    }

    #[test]
    fn poll_tax_household_target_counts_households_not_people() {
        use crate::game::actors::Actors;
        use crate::game::household::{Household, HouseholdTarget};

        let mut pop = crate::game::pop::Pop::new(10);
        pop.demographics.household = Household::with_count(4.0);
        pop.demographics.household.adult = 2.0;
        pop.demographics.household.child = 2.0;
        pop.demographics.household.elder = 1.0; // 5 people per household => 20 people total, 4 households

        let mut actors = Actors::new();
        actors.pops.insert(10, pop);

        let mut nation = Nation::new(1, "Test");
        nation.modules.push(Module::PollTax {
            target: HouseholdTarget::HOUSEHOLD,
            rate: Price::Static(1.0),
            applies_to: AppliesTo::Pops,
        });
        nation.fill_poll_tax(&mut actors, 1.0);
        assert!((actors.pops[&10].pending_tax - 4.0).abs() < 1e-9, "HOUSEHOLD target must count h.count (4), not people (20)");

        // Compare against ANY which counts all 20 people.
        actors.pops.get_mut(&10).unwrap().pending_tax = 0.0;
        nation.modules.clear();
        nation.modules.push(Module::PollTax {
            target: HouseholdTarget::ANY,
            rate: Price::Static(1.0),
            applies_to: AppliesTo::Pops,
        });
        nation.fill_poll_tax(&mut actors, 1.0);
        assert!((actors.pops[&10].pending_tax - 20.0).abs() < 1e-9);
    }

    #[test]
    fn early_market_day_subtracts_existing_holding_and_partial_buys_when_short_on_coin() {
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;

        let coin = 0usize;
        let grain = 1usize;

        let mut nation = Nation::new(1, "Test");
        nation.receive(coin, 5.0); // enough for 2.5 units at price 2.0
        nation.receive(grain, 2.0); // already holds 2.0 of target 6.0 => needs 4.0 more
        nation.modules.push(Module::PublicProvision {
            good: grain,
            target_units: 6.0,
            pricing: PublicPricing::Competitive,
            allow_debt: false,
            owned_firm: None,
        });

        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(grain, 2.0);

        let mut pop10 = crate::game::pop::Pop::new(10);
        pop10.property.insert(grain, PopPRow::new(10.0));
        let mut pops = vec![pop10];
        let mut offers = vec![SellOffer { seller: Actor::Pop(10), good: grain, amount: 10.0 }];
        let mut sales = HashMap::new();

        nation.early_market_day(&market, &Factuals::new(), &mut offers, &mut pops, &mut [], &mut sales);
        // Should partial-buy 2.5 units (spending all 5.0 coin) => holds 4.5 grain total.
        assert!((nation.holding(grain) - 4.5).abs() < 1e-9, "expected partial buy to 4.5, got {}", nation.holding(grain));
        assert!((nation.holding(coin) - 0.0).abs() < 1e-9);
        assert!((pops[0].holding(grain) - 7.5).abs() < 1e-9);

        // If nation already holds >= target (6.0), it buys 0 more even with plenty of coin.
        nation.receive(coin, 100.0);
        nation.receive(grain, 1.5); // now holds 6.0 == target
        let mut offers2 = vec![SellOffer { seller: Actor::Pop(10), good: grain, amount: 5.0 }];
        nation.early_market_day(&market, &Factuals::new(), &mut offers2, &mut pops, &mut [], &mut sales);
        assert!((nation.holding(grain) - 6.0).abs() < 1e-9);
        assert!((nation.holding(coin) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn nation_personality_drifts_toward_weighted_leaders() {
        let mut nation = Nation::new(1, "Republic");
        let king = Personality {
            aggression: 1.0,
            novelty: 0.5,
            centralization: 1.0,
            intervention: 0.8,
        };
        let senate = Personality {
            aggression: -1.0,
            novelty: 0.5,
            centralization: -0.5,
            intervention: -0.4,
        };
        nation.drift_personality(&[(king, 3.0), (senate, 1.0)]);
        // Weighted target: aggression=0.5, centralization=0.625, intervention=0.5
        assert!(nation.personality.aggression > 0.0);
        assert!(nation.personality.centralization > 0.0);
        assert!(nation.personality.intervention > 0.0);
        // Momentum keeps it strictly between 0 and target after one step.
        assert!(nation.personality.aggression < 0.5);
    }

    #[test]
    fn plan_standing_army_covers_basic_needs_and_scales_past_one_household() {
        // Per-household basic 3, common 2, gear 0.5, budget 100, plenty of manpower.
        let (wage, target) = Nation::plan_standing_army(3.0, 2.0, 0.5, 100.0, 50.0);
        assert!((wage - 3.0).abs() < 1e-9, "wage is basic needs while headcount is still budget-bound");
        assert_eq!(target, (100.0f64 / 3.5).floor());
        assert!(target > 1.0, "a realistic budget must hire many households, got {target}");
        // The wage never falls below basic needs, even at a tiny price level.
        let (low_wage, _) = Nation::plan_standing_army(0.01, 0.0, 0.0, 10.0, 5.0);
        assert!(low_wage >= Nation::MIN_SOLDIER_WAGE);
    }

    #[test]
    fn plan_standing_army_lifts_wage_toward_common_needs_only_at_the_cap() {
        // Cap 10 households. Basic+gear = 3.5, so 35 coin buys the cap at basic.
        let (wage, target) = Nation::plan_standing_army(3.0, 2.0, 0.5, 35.0, 10.0);
        assert_eq!(target, 10.0);
        assert!((wage - 3.0).abs() < 1e-9);
        // 45 coin leaves 1.0 per household spare: wage rises by that.
        let (wage, target) = Nation::plan_standing_army(3.0, 2.0, 0.5, 45.0, 10.0);
        assert_eq!(target, 10.0);
        assert!((wage - 4.0).abs() < 1e-9, "spare budget lifts the wage, got {wage}");
        // A huge budget stops at basic + common.
        let (wage, target) = Nation::plan_standing_army(3.0, 2.0, 0.5, 10_000.0, 10.0);
        assert_eq!(target, 10.0);
        assert!((wage - 5.0).abs() < 1e-9, "wage is capped at basic + common, got {wage}");
        // No budget or no manpower: nobody hired, wage still covers basic needs.
        assert_eq!(Nation::plan_standing_army(3.0, 2.0, 0.5, 0.0, 10.0), (3.0, 0.0));
        assert_eq!(Nation::plan_standing_army(3.0, 2.0, 0.5, 100.0, 0.0), (3.0, 0.0));
    }

    #[test]
    fn unarmed_soldiers_stabilize_at_manpower_baseline() {
        let mut nation = Nation::new(1, "Test");
        nation.military.size = 10.0;
        nation.military.enforcement_share = 0.0;
        // No blades, no armor held: every man still counts 1 force and 1 armor.
        assert_eq!(nation.military.stabilized_ratings(0.0, 0.0), (10.0, 10.0));
        for _ in 0..120 {
            nation.update_military_ratings();
        }
        assert!((nation.military.force - 10.0).abs() < 0.01, "baseline force = size, got {}", nation.military.force);
        assert!((nation.military.armor - 10.0).abs() < 0.01, "baseline armor = size, got {}", nation.military.armor);
        // Supplies do not change the rating for now.
        nation.receive(117, 100.0);
        assert_eq!(nation.military.stabilized_ratings(0.0, 0.0), (10.0, 10.0));
    }

    #[test]
    fn equipment_multiplies_armed_men_up_to_one_arm_and_one_armor_each() {
        let mut m = Military::default();
        m.size = 10.0;
        m.enforcement_share = 0.0;
        assert_eq!(BLADE_MULTIPLIER, 2.0);
        assert_eq!(ARMOR_MULTIPLIER, 2.0);
        // 4 armed: 6 men * 1 + 4 men * 2 = 14. 7 armored: 3 * 1 + 7 * 2 = 17.
        assert_eq!(m.stabilized_ratings(4.0, 7.0), (14.0, 17.0));
        // Fully equipped: size * multiplier.
        assert_eq!(m.stabilized_ratings(10.0, 10.0), (20.0, 20.0));
        // Spares beyond one per man add nothing.
        assert_eq!(m.stabilized_ratings(100.0, 1000.0), (20.0, 20.0));
        // Arms and armor are independent.
        assert_eq!(m.stabilized_ratings(10.0, 0.0), (20.0, 10.0));
        assert_eq!(m.stabilized_ratings(0.0, 10.0), (10.0, 20.0));
        // Negative holdings count as none.
        assert_eq!(m.stabilized_ratings(-5.0, -5.0), (10.0, 10.0));
    }

    #[test]
    fn military_ratings_roll_up_and_down_toward_manpower_and_gear() {
        let mut nation = Nation::new(1, "Test");
        nation.military.size = 10.0;
        nation.military.enforcement_share = 0.0;
        nation.receive(17, 10.0);
        nation.receive(116, 10.0);
        // Rises smoothly from 0 toward 20 (10 men, each armed and armored) without overshooting.
        let mut last = 0.0;
        for _ in 0..120 {
            nation.update_military_ratings();
            assert!(nation.military.force >= last - 1e-12);
            assert!(nation.military.force <= 20.0 + 1e-9);
            last = nation.military.force;
        }
        assert!((nation.military.force - 20.0).abs() < 0.05, "force settles at {}", nation.military.force);
        assert!((nation.military.armor - 20.0).abs() < 0.05);
        // One day moves only part of the way (rolling average, not a jump).
        let mut fresh = Nation::new(1, "Test");
        fresh.military.size = 10.0;
        fresh.military.enforcement_share = 0.0;
        fresh.receive(17, 10.0);
        fresh.update_military_ratings();
        assert!((fresh.military.force - MILITARY_RATING_RATE * 20.0).abs() < 1e-9);
        // Lose the gear: force and armor roll back down to the manpower baseline, not to 0.
        nation.pay_out(17, 10.0);
        nation.pay_out(116, 10.0);
        let mut prev = nation.military.force;
        for _ in 0..200 {
            nation.update_military_ratings();
            assert!(nation.military.force <= prev + 1e-12, "force only falls once gear is gone");
            assert!(nation.military.force >= 10.0 - 1e-9, "never below the baseline of one per man");
            prev = nation.military.force;
        }
        assert!((nation.military.force - 10.0).abs() < 0.01, "back to baseline: {}", nation.military.force);
        assert!((nation.military.armor - 10.0).abs() < 0.01);
        // Losing men lowers the target too.
        nation.military.size = 4.0;
        for _ in 0..200 {
            nation.update_military_ratings();
        }
        assert!((nation.military.force - 4.0).abs() < 0.01);
    }

    #[test]
    fn repeated_military_purchases_do_not_ratchet_force() {
        use crate::game::firm::FirmPRow;
        let coin = 0usize;
        let blades = 17usize;
        let mut nation = Nation::new(1, "Test");
        nation.receive(coin, 1000.0);
        nation.military.size = 3.0;
        nation.military.enforcement_share = 0.0;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(blades, 4.0);
        let mut firm = crate::game::firm::Firm::new(20, "Smithy".to_string());
        firm.property.insert(blades, FirmPRow { quantity: 50.0, ..Default::default() });
        let mut pops: Vec<crate::game::pop::Pop> = Vec::new();
        let mut firms = vec![firm];
        let mut sales = HashMap::new();
        for _ in 0..10 {
            let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: blades, amount: 50.0 }];
            nation.buy_military_goods(&market, &mut offers, &mut pops, &mut firms, &mut sales);
        }
        assert!((nation.holding(blades) - 3.0).abs() < 1e-9, "only one blade per man is held");
        assert_eq!(nation.military.force, 0.0, "buying gear does not add force by itself; it only raises the rolling target");
        for _ in 0..100 {
            nation.update_military_ratings();
            let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: blades, amount: 50.0 }];
            nation.buy_military_goods(&market, &mut offers, &mut pops, &mut firms, &mut sales);
        }
        // 3 men all armed: 3 * 2.0, however many buys happened.
        assert!((nation.military.force - 6.0).abs() < 0.01, "force is stable, not ratcheting: {}", nation.military.force);
    }

    #[test]
    fn empty_army_has_no_force_offence_or_defence() {
        let mut nation = Nation::new(1, "Test");
        nation.military.size = 5.0;
        nation.military.enforcement_share = 0.0;
        nation.receive(17, 5.0);
        nation.receive(116, 5.0);
        for _ in 0..50 {
            nation.update_military_ratings();
        }
        assert!(nation.military.force > 5.0 && nation.military.armor > 5.0);
        assert!(nation.military.offensive_power() > 0.0 && nation.military.defensive_power() > 0.0);
        // The men leave; the gear stays in the treasury. Everything zeroes at once.
        nation.military.size = 0.0;
        nation.update_military_ratings();
        assert_eq!(nation.military.force, 0.0);
        assert_eq!(nation.military.armor, 0.0);
        assert_eq!(nation.military.offensive_power(), 0.0);
        assert_eq!(nation.military.defensive_power(), 0.0);
        // Even a stale rating cannot make power with no men.
        nation.military.force = 99.0;
        nation.military.armor = 99.0;
        assert_eq!(nation.military.offensive_power(), 0.0);
        assert_eq!(nation.military.defensive_power(), 0.0);
        nation.update_military_ratings();
        assert_eq!((nation.military.force, nation.military.armor), (0.0, 0.0));
    }

    /// Runs one market day with `nation` and then the day's price move.
    fn nation_market_day(
        market: &mut Market,
        factuals: &Factuals,
        nation: &mut Nation,
        rng: &mut impl rand::RngCore,
    ) {
        let mut pops: Vec<crate::game::pop::Pop> = Vec::new();
        let mut firms: Vec<crate::game::firm::Firm> = Vec::new();
        market.market_day(factuals, &mut pops, &mut firms, rng, &std::collections::HashSet::new(), Some(nation));
        market.move_prices(factuals);
    }

    fn dealing_factuals() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.deal.enabled = true;
        factuals
    }

    fn armor_market() -> Market {
        let mut market = Market::new(1);
        market.currencies.push(0);
        market.set_amv(116, 1.0);
        market.set_amv(117, 1.0);
        market
    }

    #[test]
    fn unmet_military_demand_is_logged_and_pulls_armor_and_supplies_prices_up() {
        use rand::SeedableRng;
        let factuals = dealing_factuals();
        let mut market = armor_market();
        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(0, 1000.0);
        nation.military.size = 5.0;
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        nation_market_day(&mut market, &factuals, &mut nation, &mut rng);
        for good in [116usize, 117] {
            let row = &market.goods[&good];
            assert!((row.sought - 5.0).abs() < 1e-9, "good {good}: army of 5 seeks 5, got {}", row.sought);
            assert!(row.unmet > 0.0, "good {good}: unmet demand recorded");
            assert!(row.deal.stand_in_bid.is_some(), "good {good}: nation's unmet bid stands in");
            assert!(market.demand_gap(good, 0.0) > 0.0, "good {good}: founders see the gap");
        }
        let start = (market.price(116), market.price(117));
        let mut last = start;
        for _ in 0..20 {
            nation_market_day(&mut market, &factuals, &mut nation, &mut rng);
            let now = (market.price(116), market.price(117));
            assert!(now.0 >= last.0 - 1e-12 && now.1 >= last.1 - 1e-12, "prices do not fall while unmet: {last:?} -> {now:?}");
            last = now;
        }
        assert!(last.0 > start.0 * 1.2, "armor price pulled up: {} -> {}", start.0, last.0);
        assert!(last.1 > start.1 * 1.2, "supplies price pulled up: {} -> {}", start.1, last.1);
        assert!(nation.buy_bids[&116] > 1.0, "nation bid stepped up: {}", nation.buy_bids[&116]);
        assert_eq!(nation.holding(0), 1000.0, "nothing bought, nothing paid");
    }

    #[test]
    fn broke_nation_at_debt_cap_records_no_military_demand() {
        use rand::SeedableRng;
        let factuals = dealing_factuals();
        let mut market = armor_market();
        let mut nation = Nation::new(1, "Kingdom");
        nation.military.size = 5.0;
        nation.debt = nation.debt_cap();
        assert_eq!(nation.buying_power(0, true), 0.0);
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let start = (market.price(116), market.price(117));
        for _ in 0..20 {
            nation_market_day(&mut market, &factuals, &mut nation, &mut rng);
        }
        for good in [116usize, 117] {
            let row = &market.goods.get(&good);
            assert!(row.is_none_or(|row| row.sought <= 0.0), "good {good}: no phantom demand");
            assert_eq!(market.demand_gap(good, 0.0), 0.0, "good {good}: no gap");
        }
        assert_eq!((market.price(116), market.price(117)), start, "no pull from unfunded demand");
        assert_eq!(nation.debt, nation.debt_cap());
    }

    #[test]
    fn nation_military_buy_respects_asks_and_logs_bought_units() {
        let factuals = dealing_factuals();
        let mut market = armor_market();
        market.set_amv(17, 1.0);
        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(0, 1000.0);
        nation.military.size = 3.0;
        let mut firm = crate::game::firm::Firm::new(20, "Armory".to_string());
        firm.property.insert(116, crate::game::firm::FirmPRow { quantity: 10.0, ..Default::default() });
        let mut firms = vec![firm];
        let mut pops: Vec<crate::game::pop::Pop> = Vec::new();
        let coin_before = nation.holding(0) + firms[0].holding(0);

        // Day 1: the seller asks 1.5, above the nation's bid at the market price 1.0.
        let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: 116, amount: 10.0 }];
        market.deal_asks.insert((Actor::Firm(20), 116), 1.25);
        let mut sales = HashMap::new();
        let mut book = crate::game::pop::ShopBook::default();
        nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, Some(&mut book));
        assert_eq!(nation.holding(116), 0.0, "priced out by an ask above its bid");
        assert!((book.sought[&116] - 3.0).abs() < 1e-9);
        assert!((book.deal.priced_out[&116].0 - 3.0).abs() < 1e-9, "priced-out units logged");
        assert!(nation.buy_bids[&116] > 1.0, "bid steps up after being priced out");

        // Next days: the bid climbs past the ask and the nation buys at the midpoint.
        for _ in 0..10 {
            if nation.holding(116) >= 3.0 { break; }
            let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: 116, amount: 10.0 - nation.holding(116) }];
            let mut book = crate::game::pop::ShopBook::default();
            nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, Some(&mut book));
        }
        assert!((nation.holding(116) - 3.0).abs() < 1e-9, "bought one per soldier: {}", nation.holding(116));
        let paid = 1000.0 - nation.holding(0);
        // Midpoint of the bid (about 1.2519) and the ask, within one price tick.
        let tick = factuals.config.market.price_tick;
        assert!(paid / 3.0 > 1.0 && paid / 3.0 <= 1.2519 + tick + 1e-9, "paid between bid and ask: {}", paid / 3.0);
        let coin_after = nation.holding(0) + firms[0].holding(0);
        assert!((coin_before - coin_after).abs() < 1e-9, "coin conserved");
    }

    #[test]
    fn enforcement_share_trades_off_combat_manpower_and_ratings() {
        let mut m = Military::default();
        m.size = 10.0;
        // Default 50% enforcement share halves effective combat manpower and ratings.
        assert!((m.enforcement_share - 0.50).abs() < 1e-9);
        assert!((m.military_share() - 0.50).abs() < 1e-9);
        assert!((m.effective_size() - 5.0).abs() < 1e-9);
        assert_eq!(m.stabilized_ratings(0.0, 0.0), (5.0, 5.0));
        assert_eq!(m.stabilized_ratings(10.0, 10.0), (10.0, 10.0));
        for _ in 0..120 {
            m.roll_ratings(10.0, 10.0);
        }
        assert!((m.force - 10.0).abs() < 0.05);
        assert!((m.offensive_power() - 10.0).abs() < 0.05);

        // 100% enforcement share zeroes effective combat manpower, force, armor, and power.
        m.enforcement_share = 1.0;
        assert_eq!(m.effective_size(), 0.0);
        assert_eq!(m.stabilized_ratings(10.0, 10.0), (0.0, 0.0));
        m.roll_ratings(10.0, 10.0);
        assert_eq!((m.force, m.armor), (0.0, 0.0));
        assert_eq!(m.offensive_power(), 0.0);
        assert_eq!(m.defensive_power(), 0.0);
    }

    #[test]
    fn adjust_enforcement_share_is_rate_limited_to_two_percent_per_day() {
        let mut nation = Nation::new(1, "Test");
        nation.military.enforcement_share = 0.50;
        nation.authority = 0.30; // low authority + 0 enforcement held -> wants to dial up
        nation.adjust_enforcement_share(200.0);
        assert!(
            (nation.military.enforcement_share - 0.52).abs() < 1e-9,
            "must rise by at most 0.02/day, got {}",
            nation.military.enforcement_share
        );

        // High authority + ample enforcement + aggressive personality -> eases down at most 0.02/day.
        nation.authority = 0.95;
        nation.personality.aggression = 1.0;
        nation.personality.centralization = -1.0;
        nation.receive(112, 100.0);
        let before = nation.military.enforcement_share;
        nation.adjust_enforcement_share(200.0);
        assert!(
            (before - nation.military.enforcement_share - Military::MAX_ENFORCEMENT_STEP).abs() < 1e-9,
            "must ease down by at most 0.02/day"
        );
        // Many days settle at the personality floor (0.15 for max aggression, min centralization).
        for _ in 0..40 {
            nation.adjust_enforcement_share(200.0);
        }
        assert!(
            (nation.military.enforcement_share - 0.15).abs() < 1e-6,
            "settled at {}",
            nation.military.enforcement_share
        );
    }

    #[test]
    fn priority_allocation_protects_established_efficient_tax_from_new_heavy_law() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(111, 1.0);
        market.set_amv(112, 1.0);

        let mut nation = Nation::new(1, "Test");
        nation.legitimacy = 1.0;
        // Established SalesTax (weight 1.0) with positive net EMA.
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.module_stats[0].days_active = 25;
        nation.module_stats[0].revenue_ema = 20.0;
        nation.module_stats[0].cost_ema = 2.0;

        // Newly added bureaucracy-heavy VAT (weight 2.0, days_active = 0).
        nation.push_module(Module::Vat {
            rate: Price::Static(0.06),
        });

        // 100 households => base = 1.0. SalesTax needs 1.0 bur; VAT needs 2.0 bur.
        // Nation only holds 1.0 bureaucracy and ample enforcement.
        nation.receive(111, 1.0);
        nation.receive(112, 10.0);
        nation.allocate_admin_capacity(100.0, &market);

        assert_eq!(nation.module_stats[0].priority_rank, 0, "established efficient tax ranks first");
        assert_eq!(nation.module_stats[1].priority_rank, 1, "brand-new VAT ranks second");
        assert!(
            (nation.module_stats[0].effectiveness - 1.0).abs() < 1e-9,
            "established tax stays 100% funded, got {}",
            nation.module_stats[0].effectiveness
        );
        assert!(
            nation.module_stats[1].effectiveness < 1e-9,
            "new heavy VAT is starved when bureaucracy is scarce, got {}",
            nation.module_stats[1].effectiveness
        );
        assert!(nation.module_stats[0].today_cost > 0.0, "allocated admin cost recorded on module 0");
    }

    #[test]
    fn review_laws_implements_modifies_and_repeals_with_tiered_authority_costs_and_full_history() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        // 1. Implement a new law under high centralization + sufficient authority.
        let mut nation = Nation::new(1, "Autocracy");
        nation.authority = 0.80;
        nation.legitimacy = 0.75;
        nation.personality.centralization = 0.80;
        nation.personality.novelty = 0.50;
        nation.next_law_review_day = 30;
        assert!(nation.review_laws(30, 0.75, 200.0, &market, &factuals));
        assert_eq!(nation.modules.len(), 1);
        assert!(matches!(nation.modules[0], Module::Vat { .. }));
        assert_eq!(nation.law_history.len(), 1);
        assert_eq!(nation.law_history[0].action, LawAction::Implemented);
        assert!((nation.law_history[0].authority_cost - Nation::IMPLEMENT_LAW_AUTHORITY_COST).abs() < 1e-9);
        assert!((nation.authority - (0.80 - Nation::IMPLEMENT_LAW_AUTHORITY_COST)).abs() < 1e-9);

        // 2. Modify an existing tax rate under fiscal stress (smaller authority cost).
        let auth_before_mod = nation.authority;
        nation.debt_brake = 0.50;
        nation.next_law_review_day = 60;
        assert!(nation.review_laws(60, 0.75, 200.0, &market, &factuals));
        assert_eq!(nation.law_history.len(), 2);
        assert_eq!(nation.law_history[1].action, LawAction::Modified);
        assert!((nation.law_history[1].authority_cost - Nation::MODIFY_LAW_AUTHORITY_COST).abs() < 1e-9);
        assert!((nation.authority - (auth_before_mod - Nation::MODIFY_LAW_AUTHORITY_COST)).abs() < 1e-9);

        // 3. Repeal a dud established tax (cheaper than implementing, costlier than modifying).
        nation.push_module(Module::PollTax {
            target: crate::game::household::HouseholdTarget::ADULT,
            rate: Price::Static(0.10),
            applies_to: AppliesTo::Pops,
        });
        nation.module_stats[0].days_active = 30;
        nation.module_stats[0].revenue_ema = 50.0;
        nation.module_stats[0].cost_ema = 2.0;
        nation.module_stats[1].days_active = 30;
        nation.module_stats[1].revenue_ema = 0.5;
        nation.module_stats[1].cost_ema = 5.0; // negative net_ema -> dud
        let auth_before_rep = nation.authority;
        nation.next_law_review_day = 90;
        assert!(nation.review_laws(90, 0.75, 200.0, &market, &factuals));
        assert_eq!(nation.modules.len(), 1, "dud tax repealed");
        assert_eq!(nation.law_history.len(), 3, "full history retained without truncation");
        assert_eq!(nation.law_history[2].action, LawAction::Repealed);
        assert!((nation.law_history[2].authority_cost - Nation::REPEAL_LAW_AUTHORITY_COST).abs() < 1e-9);
        assert!((nation.authority - (auth_before_rep - Nation::REPEAL_LAW_AUTHORITY_COST)).abs() < 1e-9);
        assert!(
            Nation::MODIFY_LAW_AUTHORITY_COST < Nation::REPEAL_LAW_AUTHORITY_COST
                && Nation::REPEAL_LAW_AUTHORITY_COST < Nation::IMPLEMENT_LAW_AUTHORITY_COST
        );

        // 4. Low authority blocks enacting a new law.
        nation.authority = 0.15; // below IMPLEMENT_LAW_AUTHORITY_COST + 0.15
        nation.debt_brake = 1.0;
        nation.next_law_review_day = 120;
        assert!(!nation.review_laws(120, 0.75, 200.0, &market, &factuals));
        assert_eq!(nation.law_history.len(), 3);
    }

    #[test]
    fn budgetary_crisis_halves_review_cooldown_and_removes_min_days_active() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        let mut nation = Nation::new(1, "CrisisRealm");
        nation.personality.novelty = 1.0; // peacetime cooldown = 20 days
        assert_eq!(nation.law_review_cooldown(), 20);
        assert!(!nation.in_budgetary_crisis());
        assert!(!nation.in_full_default());

        // Trigger single crisis flag (Budgetary Crisis).
        nation.debt_crisis = true;
        assert!(nation.in_budgetary_crisis());
        assert!(!nation.in_full_default());
        assert_eq!(nation.law_review_cooldown(), 10, "halved cooldown with no 20-day floor");

        // Entering crisis pulls a distant peacetime next_law_review_day forward.
        nation.next_law_review_day = 90;
        assert!(!nation.review_laws(20, 0.6, 200.0, &market, &factuals));
        assert_eq!(nation.next_law_review_day, 30, "distant peacetime schedule pulled to day + crisis cooldown");

        // During budgetary crisis, an expense law (PublicProvision) is repealed
        // immediately without waiting 20 days, whereas a brand-new revenue tax keeps
        // its 20-day floor so it does not flip-flop.
        nation.authority = 0.60;
        nation.legitimacy = 0.60;
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.05),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 50.0,
            owned_firm: None,
            allow_debt: false,
        });
        nation.module_stats[0].days_active = 30;
        nation.module_stats[0].revenue_ema = 40.0;
        nation.module_stats[0].cost_ema = 1.0;
        nation.module_stats[1].days_active = 0; // brand-new expense law
        nation.module_stats[1].cost_ema = 5.0;

        assert!(nation.review_laws(30, 0.6, 200.0, &market, &factuals));
        assert_eq!(nation.modules.len(), 1, "expense law repealed immediately during crisis");
        assert_eq!(nation.law_history.last().unwrap().action, LawAction::Repealed);
        assert_eq!(nation.next_law_review_day, 40, "next review scheduled with halved crisis cooldown");
    }

    #[test]
    fn full_default_waives_authority_triggers_and_collapses_secondary_expenses() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        let mut nation = Nation::new(1, "DefaultingCrown");
        nation.receive(coin, 500.0);
        nation.revenue_ema = 50.0;
        nation.debt_brake = 1.0;
        nation.debt_crisis = true;
        nation.interest_crisis = true;
        assert!(nation.in_full_default());

        // Secondary expenses collapse to 0.0 in Full Default.
        let (total, mil, sub) = nation.budget_envelope(coin);
        assert_eq!((total, mil, sub), (0.0, 0.0, 0.0));

        // Even at 0.0 authority & 0.0 legitimacy, Full Default waives authority triggers:
        // 1) Repeal spending PublicProvision module first.
        nation.authority = 0.0;
        nation.legitimacy = 0.0;
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 100.0,
            owned_firm: None,
            allow_debt: false,
        });
        nation.next_law_review_day = 10;
        assert!(nation.review_laws(10, 0.2, 200.0, &market, &factuals));
        assert!(nation.modules.is_empty(), "spending law repealed with 0 authority");
        assert_eq!(nation.law_history.last().unwrap().action, LawAction::Repealed);

        // 2) Enact a revenue tax with 0.0 authority & 0.0 legitimacy.
        nation.next_law_review_day = 20;
        assert!(nation.review_laws(20, 0.2, 200.0, &market, &factuals));
        assert_eq!(nation.modules.len(), 1, "emergency tax enacted with 0 authority");
        assert_eq!(nation.law_history.last().unwrap().action, LawAction::Implemented);

        // 3) Modify an existing tax rate upward with 0.0 authority & 0.0 legitimacy.
        nation.next_law_review_day = 30;
        assert!(nation.review_laws(30, 0.2, 200.0, &market, &factuals));
        assert_eq!(nation.law_history.last().unwrap().action, LawAction::Modified);
    }

    #[test]
    fn default_grace_days_scales_around_thirty_day_base() {
        let mut nation = Nation::new(1, "GraceScale");

        nation.legitimacy = 0.5;
        nation.authority = 0.5;
        assert_eq!(nation.default_grace_days(0.5), 30);

        nation.legitimacy = 1.0;
        nation.authority = 1.0;
        assert_eq!(nation.default_grace_days(1.0), 45);

        nation.legitimacy = 0.0;
        nation.authority = 0.0;
        assert_eq!(nation.default_grace_days(0.0), 15);
    }

    #[test]
    fn step_default_countdown_resets_on_recovery_and_completes_default_on_expiry() {
        let mut nation = Nation::new(1, "CollapsingState");
        nation.legitimacy = 0.5;
        nation.authority = 0.5;
        nation.debt = 5000.0;
        nation.debt_crisis = true;
        nation.interest_crisis = true;
        nation.military.target_size = 25.0;
        nation.enforcement_pressure = 3.0;
        nation.personality.aggression = 0.6;
        nation.personality.centralization = 0.7;
        nation.personality.intervention = -0.4;
        nation.personality.novelty = 0.05;
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 50.0,
            owned_firm: None,
            allow_debt: false,
        });
        nation.push_module(Module::Vat { rate: Price::Static(0.06) });

        // Count up 5 days, then recover -> counter resets to 0.
        for d in 1..=5 {
            assert!(!nation.step_default_countdown(d, 0.5));
        }
        assert_eq!(nation.full_default_days, 5);

        nation.interest_crisis = false;
        assert!(!nation.step_default_countdown(6, 0.5));
        assert_eq!(nation.full_default_days, 0);

        // Re-enter Full Default and run all 30 grace days -> completes default.
        nation.interest_crisis = true;
        let grace = nation.default_grace_days(0.5);
        assert_eq!(grace, 30);
        for d in 10..(10 + grace - 1) {
            assert!(!nation.step_default_countdown(d, 0.5));
        }
        assert!(nation.step_default_countdown(10 + grace - 1, 0.5));

        assert_eq!(nation.debt, 0.0, "all debt cancelled");
        assert!(!nation.debt_crisis && !nation.interest_crisis, "crisis flags cleared");
        assert_eq!(nation.debt_brake, 1.0);
        assert_eq!(nation.full_default_days, 0);
        assert_eq!(nation.default_count, 1);
        assert_eq!(nation.military.target_size, 0.0, "military target closed");
        assert_eq!(nation.enforcement_pressure, 0.0);
        assert_eq!(nation.modules.len(), 1, "PublicProvision closed, VAT kept");
        assert!(matches!(nation.modules[0], Module::Vat { .. }));
        assert_eq!(nation.law_history.len(), 1);
        assert_eq!(nation.law_history[0].action, LawAction::Defaulted);
        // Regime collapse flipped personality & reset legitimacy/authority.
        assert!((nation.personality.aggression - (-0.6)).abs() < 1e-9);
        assert!((nation.personality.centralization - (-0.7)).abs() < 1e-9);
        assert!((nation.personality.intervention - 0.4).abs() < 1e-9);
        assert!((nation.personality.novelty - (-0.5)).abs() < 1e-9);
        assert!((nation.legitimacy - 0.25).abs() < 1e-9);
        assert!((nation.authority - 0.25).abs() < 1e-9);
    }

    #[test]
    fn allocate_admin_capacity_never_lets_public_provision_starve_sole_sales_tax() {
        let mut market = Market::new(1);
        market.set_amv(111, 1.0);
        market.set_amv(112, 1.0);

        let mut nation = Nation::new(1, "Kingdom");
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget { goods: vec![10], ..Default::default() },
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::PublicProvision {
            good: 3,
            target_units: 10.0,
            pricing: PublicPricing::Margin(-0.15),
            allow_debt: false,
            owned_firm: None,
        });
        // Even after an early negative net_ema day, the sole revenue tax must
        // never be outranked or starved to 0% by PublicProvision.
        nation.module_stats[0].days_active = 15;
        nation.module_stats[0].revenue_ema = 0.0;
        nation.module_stats[0].cost_ema = 2.0; // negative net_ema
        nation.module_stats[0].effectiveness = 0.0;

        // No held bureaucracy/enforcement: only the 0.25 * base informal court baseline.
        nation.allocate_admin_capacity(100.0, &market);

        assert_eq!(nation.module_stats[0].priority_rank, 0, "sole SalesTax ranks first");
        assert_eq!(nation.module_stats[1].priority_rank, 1, "PublicProvision ranks second");
        assert!(
            nation.module_stats[0].effectiveness > 0.15,
            "sole SalesTax receives the informal baseline instead of 0%, got {}",
            nation.module_stats[0].effectiveness
        );
        assert!(
            nation.module_stats[1].effectiveness < 1e-9,
            "PublicProvision gets remaining capacity after sole SalesTax, got {}",
            nation.module_stats[1].effectiveness
        );
    }

    #[test]
    fn admin_bid_ceiling_and_nation_buy_clamp_runaway_admin_and_military_bids() {
        let factuals = dealing_factuals();
        let coin = 0usize;
        let mut market = armor_market();
        market.set_amv(111, 200.0);
        market.set_amv(112, 200.0);
        market.set_amv(116, 500.0);

        let mut nation = Nation::new(1, "AnchoredCrown");
        nation.receive(coin, 100.0);
        nation.revenue_ema = 40.0;
        nation.debt_brake = 1.0;

        // 1. Revenue tax sets a soft cap at 0.75 * return_per_admin.
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.module_stats[0].revenue_ema = 40.0;
        // 1600 households => base = 16, tax_admin_need(111) = 16 => return_per_admin = 2.5 => soft_cap = 1.875.
        let tax_only_cap = nation.admin_bid_ceiling(111, 1600.0);
        assert!(
            (tax_only_cap - 1.875).abs() < 1e-6,
            "expected 0.75 * (40 / 16) = 1.875, got {tax_only_cap}"
        );

        // 2. Adding a spending law applies downward cost pressure on bureaucracy ceiling.
        nation.push_module(Module::PublicProvision {
            good: 3,
            target_units: 10.0,
            pricing: PublicPricing::Margin(-0.15),
            allow_debt: false,
            owned_firm: None,
        });
        let with_spending_cap = nation.admin_bid_ceiling(111, 1600.0);
        assert!(
            with_spending_cap < tax_only_cap && with_spending_cap >= 0.25,
            "spending law should pull admin cap down ({with_spending_cap} < {tax_only_cap})"
        );

        // 3. Pre-seed runaway bids for bureaucracy (111) and armor (116) and verify
        //    buy_admin_goods_booked & buy_military_goods_booked pull them down to ceiling.
        nation.buy_bids.insert(111, 2500.0);
        nation.buy_bids.insert(116, 3000.0);
        nation.military.size = 5.0;
        let mut offers = Vec::new();
        let mut pops = Vec::new();
        let mut firms = Vec::new();
        let mut sales = HashMap::new();
        let mut book = crate::game::pop::ShopBook::default();

        nation.buy_admin_goods_booked(
            &market,
            &factuals,
            &mut offers,
            &mut pops,
            &mut firms,
            1600.0,
            &mut sales,
            Some(&mut book),
        );
        assert!(
            nation.buy_bids[&111] <= with_spending_cap + 1e-9,
            "bureaucracy bid clamped to ceiling {with_spending_cap}, got {}",
            nation.buy_bids[&111]
        );

        let (_, mil_budget, _) = nation.budget_envelope(coin);
        nation.buy_military_goods_booked(
            &market,
            &factuals,
            &mut offers,
            &mut pops,
            &mut firms,
            &mut sales,
            Some(&mut book),
        );
        assert!(
            nation.buy_bids[&116] <= mil_budget.max(10.0) + 1e-9,
            "armor bid clamped to military budget ceiling {}, got {}",
            mil_budget.max(10.0),
            nation.buy_bids[&116]
        );
    }

    #[test]
    fn review_laws_personality_spectrum_neutral_small_state_and_centralizing_interventionist() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let mut factuals = Factuals::new();
        // Add bread (3) and jewelry (50) so PublicProvision & Ban candidates exist.
        for (id, name) in [(3usize, "bread"), (50usize, "jewelry")] {
            factuals.goods.insert(
                id,
                crate::game::good::Good {
                    id,
                    name: name.into(),
                    class: None,
                    decay_rate: 0.05,
                    wear_rate: 0.0,
                    decay_result: HashMap::new(),
                    mass: 1.0,
                    volume: 0.0,
                    tags: Default::default(),
                    categories: vec![],
                },
            );
        }

        // 1. Neutral (0, 0, 0, 0): actively enacts neutral laws without diving into
        //    extreme laws (VAT, WealthTax, Ban, or state-owned PublicProvision).
        let mut neutral = Nation::new(1, "Midpoint");
        neutral.authority = 0.90;
        neutral.legitimacy = 0.80;
        neutral.receive(coin, 500.0);
        neutral.revenue_ema = 20.0;
        neutral.debt_brake = 1.0;
        for step in 0..3u64 {
            neutral.authority = 0.90;
            neutral.next_law_review_day = 30 + step * 30;
            assert!(
                neutral.review_laws(30 + step * 30, 0.80, 200.0, &market, &factuals),
                "neutral ruler should actively enact balanced law #{step}"
            );
        }
        assert_eq!(neutral.modules.len(), 3);
        assert!(
            !neutral.modules.iter().any(|m| matches!(
                m,
                Module::Vat { .. }
                    | Module::WealthTax { .. }
                    | Module::Ban { .. }
                    | Module::PublicProvision { owned_firm: Some(_), .. }
            )),
            "neutral ruler must not enact extreme laws, got {:?}",
            neutral.modules
        );

        // 2. Small-state (-0.7, -0.7, -0.7): prefers repealing extra laws to shrink the state.
        let mut small = Nation::new(2, "Minarchist");
        small.authority = 0.80;
        small.legitimacy = 0.80;
        small.receive(coin, 500.0);
        small.revenue_ema = 20.0;
        small.debt_brake = 1.0;
        small.personality.centralization = -0.7;
        small.personality.intervention = -0.7;
        small.personality.aggression = -0.7;
        small.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.05),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        small.push_module(Module::PublicProvision {
            good: 3,
            target_units: 10.0,
            pricing: PublicPricing::Margin(-0.15),
            allow_debt: false,
            owned_firm: None,
        });
        small.next_law_review_day = 30;
        assert!(small.review_laws(30, 0.80, 200.0, &market, &factuals));
        assert_eq!(small.modules.len(), 1, "small-state ruler repealed PublicProvision");
        assert_eq!(small.law_history.last().unwrap().action, LawAction::Repealed);

        // 3. Centralizing + interventionist (+0.7, +0.7): enacts state-owned
        //    PublicProvision / VAT / WealthTax / Ban.
        let mut etatist = Nation::new(3, "Dirigiste");
        etatist.authority = 0.90;
        etatist.legitimacy = 0.80;
        etatist.receive(coin, 500.0);
        etatist.revenue_ema = 20.0;
        etatist.debt_brake = 1.0;
        etatist.personality.centralization = 0.7;
        etatist.personality.intervention = 0.7;
        for step in 0..4u64 {
            etatist.authority = 0.90;
            etatist.next_law_review_day = 30 + step * 30;
            assert!(etatist.review_laws(30 + step * 30, 0.80, 200.0, &market, &factuals));
        }
        assert!(
            etatist.modules.iter().any(|m| matches!(m, Module::PublicProvision { owned_firm: Some(_), .. })),
            "centralizing+interventionist ruler should create state-owned PublicProvision, got {:?}",
            etatist.modules
        );
        assert!(
            etatist.modules.iter().any(|m| matches!(m, Module::Vat { .. } | Module::WealthTax { .. } | Module::Ban { .. })),
            "centralizing+interventionist ruler should enact VAT/WealthTax/Ban, got {:?}",
            etatist.modules
        );
    }

    #[test]
    fn internal_bureaucracy_firm_spawns_syncs_target_and_has_losses_covered() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let mut factuals = Factuals::new();
        let mut proc121 = crate::game::process::Process::new(121, "make bureaucracy", 0);
        proc121.outputs.push(crate::game::process::ProcessOutput::new(111, 1.0, false));
        factuals.processes.insert(121, proc121);

        let mut nation = Nation::new(1, "Kingdom");
        nation.receive(coin, 100.0);
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });

        let mut firms = HashMap::new();
        let mut next = 50usize;
        nation.ensure_owned_firms(&mut factuals, &mut market, &mut firms, &mut next);
        let b_id = nation.bureaucracy_firm.expect("bureaucracy firm spawned");
        assert_eq!(b_id, 50);
        assert!(market.firms.contains(&b_id));
        assert!(market.ownership.iter().any(|r| {
            r.subject == crate::game::market::OwnershipSubject::Firm(b_id) && r.holder == Actor::Nation(1)
        }));
        assert_eq!(firms[&b_id].strategy.lines[0].process, 121);

        // Coin conservation on initial seed transfer.
        let total_coin_after_seed = nation.holding(coin) + firms[&b_id].holding(coin);
        assert!((total_coin_after_seed - 100.0).abs() < 1e-9, "seed transfer must conserve coin");

        assert_eq!(firms[&b_id].production_line.len(), 1, "bureaucracy firm must have a ProductionLine");
        assert_eq!(firms[&b_id].production_line[0].process, 121);

        // Sync target_runs and production_line[0].target to bureaucracy_needs(1000.0).0 = 20.0.
        nation.sync_bureaucracy_firm_target(&mut firms, &factuals, 1000.0);
        let expected_target = nation.bureaucracy_needs(1000.0).0;
        assert!((firms[&b_id].strategy.lines[0].target_runs - expected_target).abs() < 1e-9);
        assert!(
            (firms[&b_id].production_line[0].target.unwrap_or(0.0) - expected_target).abs() < 1e-9,
            "ProductionLine target must sync with bureaucracy_needs"
        );

        // Clearing production_line and re-syncing must restore it.
        firms.get_mut(&b_id).unwrap().production_line.clear();
        nation.sync_bureaucracy_firm_target(&mut firms, &factuals, 1000.0);
        assert_eq!(firms[&b_id].production_line.len(), 1);
        assert_eq!(firms[&b_id].production_line[0].process, 121);
        assert!((firms[&b_id].production_line[0].target.unwrap_or(0.0) - expected_target).abs() < 1e-9);

        // Operating losses on the internal bureaucracy firm are covered by the state.
        let firm = firms.get_mut(&b_id).unwrap();
        firm.budget.input_cost = 12.0;
        firm.budget.wage = 8.0;
        firm.budget.sold_value = 5.0; // loss = 15.0
        let nation_before = nation.holding(coin);
        let firm_before = firm.holding(coin);
        let minted = nation.cover_firm_losses(&mut firms, coin);
        assert_eq!(minted, 0.0, "treasury had plenty of coin");
        assert!((nation.holding(coin) - (nation_before - 15.0)).abs() < 1e-9);
        assert!((firms[&b_id].holding(coin) - (firm_before + 15.0)).abs() < 1e-9);
        assert!((nation.last_day.losses_covered - 15.0).abs() < 1e-9);

        // Excess coin above the working-capital reserve (50.0) remits back to the state treasury.
        {
            let firm = firms.get_mut(&b_id).unwrap();
            firm.budget.input_cost = 0.0;
            firm.budget.wage = 0.0;
            firm.budget.sold_value = 0.0;
            firm.receive_good(coin, 100.0); // now holds 120.0
        }
        let total_before_remit = nation.holding(coin) + firms[&b_id].holding(coin);
        let minted2 = nation.cover_firm_losses(&mut firms, coin);
        assert_eq!(minted2, 0.0);
        assert!((firms[&b_id].holding(coin) - 50.0).abs() < 1e-9, "firm keeps 50.0 reserve");
        assert!(
            ((nation.holding(coin) + firms[&b_id].holding(coin)) - total_before_remit).abs() < 1e-9,
            "remittance must conserve coin"
        );

        // Also check admin_bid_ceiling scales up when tax effectiveness is underfunded (0.25).
        nation.revenue_ema = 40.0;
        nation.module_stats[0].revenue_ema = 40.0;
        nation.module_stats[0].effectiveness = 1.0;
        let full_eff_cap = nation.admin_bid_ceiling(111, 1600.0);
        nation.module_stats[0].effectiveness = 0.25;
        let low_eff_cap = nation.admin_bid_ceiling(111, 1600.0);
        assert!(
            (low_eff_cap - full_eff_cap * 4.0).abs() < 1e-6,
            "marginal return per bureaucracy should scale with effective admin ({low_eff_cap} vs 4 * {full_eff_cap})"
        );
    }

    #[test]
    fn per_law_soft_lockout_blocks_flip_flop_except_net_loss_in_budgetary_crisis() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        let mut nation = Nation::new(1, "SteadyRealm");
        nation.authority = 0.90;
        nation.legitimacy = 0.80;
        nation.receive(coin, 500.0);
        nation.revenue_ema = 20.0;
        nation.debt_brake = 1.0;
        nation.personality.novelty = 1.0; // peacetime cooldown = 20 => lockout = 60 days

        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::IncomeTax { rate: Price::Static(0.05) });
        nation.module_stats[0].days_active = 40;
        nation.module_stats[0].revenue_ema = 20.0;
        nation.module_stats[1].days_active = 40;
        nation.module_stats[1].revenue_ema = 0.1;
        nation.module_stats[1].cost_ema = 5.0; // net loss

        // Lock out IncomeTax until day 90 (as if enacted on day 30).
        nation.law_lockouts.insert("IncomeTax".to_string(), 90);

        // Peacetime (not in crisis): IncomeTax cannot be repealed on day 50 despite net loss.
        nation.next_law_review_day = 50;
        let _ = nation.review_laws(50, 0.80, 200.0, &market, &factuals);
        assert!(
            nation.modules.iter().any(|m| matches!(m, Module::IncomeTax { .. })),
            "peacetime lockout must block repealing IncomeTax before day 90"
        );

        // Budgetary crisis must NOT bypass lockout to repeal a revenue tax (prevents
        // crisis flip-flop loops), but DOES lift lockout to repeal an expense law.
        nation.debt_crisis = true;
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 20.0,
            owned_firm: None,
            allow_debt: false,
        });
        nation.law_lockouts.insert("PublicProvision:3".to_string(), 90);
        nation.next_law_review_day = 60;
        assert!(nation.review_laws(60, 0.80, 200.0, &market, &factuals));
        assert!(
            nation.modules.iter().any(|m| matches!(m, Module::IncomeTax { .. })),
            "budgetary crisis must NOT bypass lockout to repeal a revenue tax"
        );
        assert!(
            !nation.modules.iter().any(|m| matches!(m, Module::PublicProvision { .. })),
            "budgetary crisis must lift lockout to repeal an expense law"
        );
        // Repealing PublicProvision re-locks it for 3 crisis cycles (3 * 10 = 30 days => until day 90).
        assert!(nation.is_law_locked_out("PublicProvision:3", 70));
        assert!(!nation.is_law_locked_out("PublicProvision:3", 90));
    }

    #[test]
    fn four_decrees_conserve_coin_apply_buffs_use_shorter_recess_and_lockout() {
        let coin = 0usize;
        let mut nation = Nation::new(1, "DecreeCrown");
        nation.authority = 0.90;
        nation.legitimacy = 0.80;
        nation.revenue_ema = 10.0;
        nation.personality.novelty = 0.0; // peacetime cooldown = 35 => decree recess = 17, lockout = 105
        nation.receive(coin, 1000.0); // safety_buffer = 30 * 10 = 300 => surplus = 700

        let mut pops = HashMap::new();
        for (pid, hh, cash) in [(1usize, 10.0, 100.0), (2usize, 30.0, 200.0)] {
            let mut pop = crate::game::pop::Pop::new(pid);
            pop.demographics.household.count = hh;
            pop.receive_payment(coin, cash);
            pops.insert(pid, pop);
        }

        // 1. GoodwillDisbursement: shorter recess, anti-spam lockout, coin conservation, mood + legitimacy boost.
        let total_before = nation.holding(coin) + pops.values().map(|p| p.holding(coin)).sum::<f64>();
        let happy_before = pops[&1].sentiment.happiness();
        assert!(nation.enact_decree(30, DecreeKind::GoodwillDisbursement, "surplus".into(), 40.0));
        assert_eq!(nation.next_law_review_day, 30 + 17, "shorter half-cooldown recess");
        assert!(nation.is_decree_locked_out("GoodwillDisbursement", 100));
        assert!(!nation.enact_decree(50, DecreeKind::GoodwillDisbursement, "spam".into(), 40.0));
        let (_, disbursed) = nation.tick_decrees(&mut pops, coin);
        assert!(disbursed > 0.0, "surplus goodwill disbursement should pay households");
        let total_after = nation.holding(coin) + pops.values().map(|p| p.holding(coin)).sum::<f64>();
        assert!((total_after - total_before).abs() < 1e-9, "GoodwillDisbursement must conserve coin");
        assert!(pops[&1].sentiment.happiness() > happy_before, "disbursement should lift pop happiness");
        assert!(nation.legitimacy_push >= 0.04, "disbursement should push legitimacy");
        assert!(!nation.has_active_decree("GoodwillDisbursement"), "one-shot decree expires after 1 tick");

        // 2. SpecialTax: collects coin-conserving daily surcharge from pops for 20 days.
        let total_before = nation.holding(coin) + pops.values().map(|p| p.holding(coin)).sum::<f64>();
        assert!(nation.enact_decree(40, DecreeKind::SpecialTax { rate: 0.03 }, "bridge".into(), 40.0));
        let (tax_day1, _) = nation.tick_decrees(&mut pops, coin);
        assert!(tax_day1 > 0.0, "SpecialTax should collect coin");
        let total_after = nation.holding(coin) + pops.values().map(|p| p.holding(coin)).sum::<f64>();
        assert!((total_after - total_before).abs() < 1e-9, "SpecialTax must conserve coin");
        assert!(nation.has_active_decree("SpecialTax"), "SpecialTax remains active for 19 more days");

        // 3. BureaucracyReform: reduces bureaucracy_needs by 20% and adds +0.10 effectiveness.
        let (b_before, _) = nation.bureaucracy_needs(500.0);
        assert!(nation.enact_decree(50, DecreeKind::BureaucracyReform, "reform".into(), 500.0));
        let (b_after, _) = nation.bureaucracy_needs(500.0);
        assert!((b_after - b_before * 0.80).abs() < 1e-9, "BureaucracyReform reduces bureaucracy need by 20%");

        // 4. MilitaryReform: reduces enforcement need by 15% and boosts effective_military_size by 15%.
        nation.military.size = 20.0;
        nation.military.enforcement_share = 0.25;
        let eff_before = nation.effective_military_size();
        let (_, e_before) = nation.bureaucracy_needs(500.0);
        assert!(nation.enact_decree(60, DecreeKind::MilitaryReform, "drills".into(), 500.0));
        let eff_after = nation.effective_military_size();
        let (_, e_after) = nation.bureaucracy_needs(500.0);
        assert!((eff_after - eff_before * 1.15).abs() < 1e-9, "MilitaryReform boosts effective_military_size by 15%");
        assert!((e_after - e_before * 0.85).abs() < 1e-9, "MilitaryReform reduces enforcement need by 15%");
        assert_eq!(nation.law_history.iter().filter(|h| h.action == LawAction::Decreed).count(), 4);
    }

    #[test]
    fn public_provision_gates_buy_by_effectiveness_budget_and_crisis_debt() {
        let coin = 0usize;
        let bread = 1usize;
        let mut market = Market::new(2);
        market.currencies.push(coin);
        market.time_price = 2.0;
        let factuals = Factuals::new();

        let make_seller_firm = || {
            let mut firm = crate::game::firm::Firm::new(0, "Bakery".into());
            firm.receive_good(bread, 500.0);
            firm
        };

        // 1. At effectiveness == 0.0, PublicProvision buys 0 units.
        let mut nation = Nation::new(1, "StarvedProvision");
        nation.receive(coin, 500.0);
        nation.revenue_ema = 50.0;
        nation.debt_brake = 1.0;
        nation.push_module(Module::PublicProvision {
            good: bread,
            pricing: PublicPricing::Competitive,
            target_units: 100.0,
            owned_firm: None,
            allow_debt: true,
        });
        nation.module_stats[0].effectiveness = 0.0;

        let mut offers = vec![SellOffer {
            seller: Actor::Firm(0),
            good: bread,
            amount: 500.0,
        }];
        let mut pops = Vec::new();
        let mut firms = vec![make_seller_firm()];
        let mut sales = HashMap::new();
        let minted = nation.early_market_day_booked(
            &market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, None,
        );
        assert_eq!(minted, 0.0);
        assert_eq!(nation.holding(bread), 0.0, "0.0 effectiveness must buy 0 units");
        assert_eq!(nation.last_day.goods_bought, 0.0);

        // 2. At effectiveness == 1.0, total spend is capped to subsidy_budget.
        let mut nation2 = Nation::new(2, "CappedProvision");
        nation2.receive(coin, 500.0);
        nation2.revenue_ema = 20.0;
        nation2.debt_brake = 1.0;
        nation2.push_module(Module::PublicProvision {
            good: bread,
            pricing: PublicPricing::Competitive,
            target_units: 200.0, // 200 * 2.0 = 400.0, far above subsidy_budget
            owned_firm: None,
            allow_debt: true,
        });
        nation2.module_stats[0].effectiveness = 1.0;
        let (_, _, subsidy_budget) = nation2.budget_envelope(coin);
        assert!(subsidy_budget > 0.0 && subsidy_budget < 400.0);

        let mut offers2 = vec![SellOffer {
            seller: Actor::Firm(0),
            good: bread,
            amount: 500.0,
        }];
        let mut firms2 = vec![make_seller_firm()];
        let mut sales2 = HashMap::new();
        let _ = nation2.early_market_day_booked(
            &market, &factuals, &mut offers2, &mut pops, &mut firms2, &mut sales2, None,
        );
        assert!(
            nation2.last_day.goods_bought <= subsidy_budget + 1e-6,
            "PublicProvision spend ({:.2}) must not exceed subsidy_budget ({:.2})",
            nation2.last_day.goods_bought,
            subsidy_budget
        );
        assert!(nation2.holding(bread) > 0.0, "should still buy up to subsidy_budget");

        // 3. During in_budgetary_crisis(), allow_debt is overridden to false so no new debt is taken.
        let mut nation3 = Nation::new(3, "CrisisProvision");
        nation3.receive(coin, 0.0); // empty treasury
        nation3.revenue_ema = 40.0;
        nation3.debt_brake = 0.8;
        nation3.debt_crisis = true;
        nation3.push_module(Module::PublicProvision {
            good: bread,
            pricing: PublicPricing::Competitive,
            target_units: 50.0,
            owned_firm: None,
            allow_debt: true,
        });
        nation3.module_stats[0].effectiveness = 1.0;

        let mut offers3 = vec![SellOffer {
            seller: Actor::Firm(0),
            good: bread,
            amount: 500.0,
        }];
        let mut firms3 = vec![make_seller_firm()];
        let mut sales3 = HashMap::new();
        let debt_before = nation3.debt;
        let minted3 = nation3.early_market_day_booked(
            &market, &factuals, &mut offers3, &mut pops, &mut firms3, &mut sales3, None,
        );
        assert_eq!(minted3, 0.0, "must not mint debt for PublicProvision during budgetary crisis");
        assert_eq!(nation3.debt, debt_before, "PublicProvision must not borrow during crisis");
        assert_eq!(nation3.holding(bread), 0.0);
    }

    #[test]
    fn crisis_lifts_lockout_for_expense_repeals_and_tax_enacts_but_protects_new_taxes() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        // Part A: Locked-out revenue tax can be enacted during budgetary crisis, and
        // a newly enacted (<20 days) revenue tax is NOT repealed in a 17-day loop.
        let mut nation = Nation::new(1, "CrisisLockout");
        nation.authority = 0.90;
        nation.legitimacy = 0.80;
        nation.revenue_ema = 20.0;
        nation.debt_crisis = true;
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.14), // high enough that Step 2 yields to Step 3
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.module_stats[0].days_active = 40;
        nation.module_stats[0].revenue_ema = 20.0;

        // Lock out all candidate revenue taxes far into the future.
        for key in ["IncomeTax", "PollTax", "Vat", "WealthTax", "SalesTax:all"] {
            nation.law_lockouts.insert(key.to_string(), 500);
        }
        nation.next_law_review_day = 50;
        assert!(nation.review_laws(50, 0.80, 200.0, &market, &factuals));
        assert_eq!(
            nation.modules.len(),
            2,
            "budgetary crisis must lift lockout to enact a revenue tax"
        );
        assert_eq!(nation.law_history.last().unwrap().action, LawAction::Implemented);

        // Simulate 17 days later with 0 effectiveness and negative net_ema: must NOT repeal it!
        nation.module_stats[1].days_active = 17;
        nation.module_stats[1].effectiveness = 0.0;
        nation.module_stats[1].cost_ema = 5.0;
        nation.authority = 0.90;
        nation.next_law_review_day = 67;
        let _ = nation.review_laws(67, 0.80, 200.0, &market, &factuals);
        assert!(
            nation.modules.len() >= 2,
            "newly enacted revenue tax (<20 days / locked out / 0 eff) must not be repealed in a 17-day crisis loop"
        );
        assert_ne!(
            nation.law_history.last().unwrap().action,
            LawAction::Repealed,
            "must not repeal the new revenue tax"
        );
    }

    #[test]
    fn complete_default_repeals_all_non_revenue_laws_and_clears_decrees_keeping_taxes() {
        let mut nation = Nation::new(1, "CollapseRealm");
        nation.debt = 500.0;
        nation.debt_crisis = true;
        nation.interest_crisis = true;

        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::IncomeTax { rate: Price::Static(0.05) });
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 50.0,
            owned_firm: None,
            allow_debt: false,
        });
        nation.push_module(Module::Ban {
            target: crate::game::module::GoodTarget {
                goods: vec![4],
                ..Default::default()
            },
            bureaucracy_cost: 1.0,
        });
        nation.push_module(Module::Charter {
            target: crate::game::module::GoodTarget {
                goods: vec![6],
                ..Default::default()
            },
            holders: vec![Actor::Firm(9)],
        });
        nation.push_module(Module::MonopolyCharter {
            target: crate::game::module::GoodTarget {
                goods: vec![7],
                ..Default::default()
            },
            holder: Actor::Firm(9),
        });
        nation.active_decrees.push(ActiveDecree {
            kind: DecreeKind::BureaucracyReform,
            enacted_day: 80,
            days_remaining: 20,
        });
        nation.active_decrees.push(ActiveDecree {
            kind: DecreeKind::SpecialTax { rate: 0.03 },
            enacted_day: 90,
            days_remaining: 10,
        });

        nation.complete_default(100);

        assert_eq!(nation.debt, 0.0);
        assert!(nation.active_decrees.is_empty(), "complete_default must clear active_decrees");
        assert_eq!(nation.modules.len(), 2, "only the 2 revenue taxes should remain");
        assert!(
            nation.modules.iter().all(Nation::is_revenue_tax),
            "all non-revenue expense laws must be repealed on complete_default"
        );
        let last = nation.law_history.last().unwrap();
        assert_eq!(last.action, LawAction::Defaulted);
        assert!(
            last.summary.contains("closed 4 spending law(s)"),
            "summary should report all 4 closed non-revenue laws: {}",
            last.summary
        );
    }

    #[test]
    fn goodwill_disbursement_fires_when_flush_and_decayed_bureaucracy_does_not_false_trigger_admin_strained() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        let mut nation = Nation::new(1, "FlushRealm");
        nation.authority = 0.90;
        nation.legitimacy = 0.80;
        nation.revenue_ema = 10.0;
        nation.debt = 0.0;
        nation.debt_brake = 1.0;
        // Centralizing/interventionist = 0.0 (neutral), shrink_bias = 0.0.
        // Fill modules with four light laws (min tax rates) so Steps 1-4 are idle
        // and review_laws reaches Step 5 (Decrees).
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.01),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::IncomeTax { rate: Price::Static(0.01) });
        nation.push_module(Module::PollTax {
            target: crate::game::household::HouseholdTarget::default(),
            rate: Price::Static(0.05),
            applies_to: AppliesTo::Pops,
        });
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 10.0,
            owned_firm: None,
            allow_debt: false,
        });
        for st in &mut nation.module_stats {
            st.effectiveness = 1.0;
            st.days_active = 40;
            st.revenue_ema = 5.0;
        }

        // End-of-day holding(111) == 0.0 (bureaucracy decays 100%/day), yet effectiveness is 1.0.
        assert_eq!(nation.holding(111), 0.0);
        let buffer_target = (nation.revenue_ema * nation.personality.gov_buffer_days()).max(10.0);
        nation.receive(coin, buffer_target * 1.8); // > 1.5x buffer_target

        nation.next_law_review_day = 50;
        assert!(nation.review_laws(50, 0.80, 500.0, &market, &factuals));
        assert!(
            nation.has_active_decree("GoodwillDisbursement"),
            "GoodwillDisbursement should fire when flush and modules are at 1.0 effectiveness (holding(111)==0 must not false-trigger BureaucracyReform)"
        );
        assert!(
            !nation.has_active_decree("BureaucracyReform"),
            "BureaucracyReform must not false-trigger when all modules have effectiveness == 1.0"
        );
    }

    #[test]
    fn budgetary_crisis_stops_new_debt_in_admin_buys_loss_cover_and_soldier_wages() {
        let coin = 0usize;
        let bureaucracy = 111usize;

        // (a) buy_admin_goods_booked
        let mut market = Market::new(1);
        market.currencies.push(coin);
        market.set_amv(bureaucracy, 5.0);
        let factuals = Factuals::new();
        let mut seller = crate::game::pop::Pop::new(10);
        seller.property.insert(bureaucracy, crate::game::pop::PopPRow { quantity: 500.0, ..Default::default() });
        let mk_offers = || vec![SellOffer { seller: Actor::Pop(10), good: bureaucracy, amount: 500.0 }];

        let mut crisis = Nation::new(1, "CrisisAdmin");
        crisis.revenue_ema = 40.0;
        crisis.debt = 5.0;
        crisis.debt_crisis = true; // single flag: budgetary crisis
        assert!(crisis.in_budgetary_crisis() && !crisis.in_full_default());
        let mut pops = vec![seller.clone()];
        let mut firms = Vec::new();
        let mut sales = HashMap::new();
        let mut offers = mk_offers();
        let debt_before = crisis.debt;
        let minted = crisis.buy_admin_goods_booked(
            &market, &factuals, &mut offers, &mut pops, &mut firms, 1000.0, &mut sales, None,
        );
        assert_eq!(minted, 0.0, "no debt minted for admin goods in budgetary crisis");
        assert!((crisis.debt - debt_before).abs() < 1e-9);

        // Control: outside crisis the same empty treasury does borrow.
        let mut calm = Nation::new(2, "CalmAdmin");
        calm.revenue_ema = 40.0;
        let mut pops = vec![seller.clone()];
        let mut offers = mk_offers();
        let minted = calm.buy_admin_goods_booked(
            &market, &factuals, &mut offers, &mut pops, &mut firms, 1000.0, &mut sales, None,
        );
        assert!(minted > 0.0, "outside crisis admin buys may still borrow");

        // Crisis with treasury coin on hand still spends that coin.
        let mut crisis_cash = Nation::new(3, "CrisisAdminCash");
        crisis_cash.revenue_ema = 40.0;
        crisis_cash.debt_crisis = true;
        crisis_cash.receive(coin, 50.0);
        let mut pops = vec![seller.clone()];
        let mut offers = mk_offers();
        let minted = crisis_cash.buy_admin_goods_booked(
            &market, &factuals, &mut offers, &mut pops, &mut firms, 1000.0, &mut sales, None,
        );
        assert_eq!(minted, 0.0);
        assert!(crisis_cash.holding(bureaucracy) > 0.0, "crisis still buys admin goods with cash on hand");

        // (b) cover_firm_losses: internal bureaucracy firm + state-owned PublicProvision firm.
        let mut market2 = Market::new(1);
        market2.currencies.push(coin);
        let mut factuals2 = Factuals::new();
        let mut proc121 = crate::game::process::Process::new(121, "make bureaucracy", 0);
        proc121.outputs.push(crate::game::process::ProcessOutput::new(111, 1.0, false));
        factuals2.processes.insert(121, proc121);
        let mut nation = Nation::new(4, "CrisisCover");
        nation.revenue_ema = 40.0;
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 10.0,
            owned_firm: None,
            allow_debt: true,
        });
        let mut firms_map = HashMap::new();
        let mut next = 50usize;
        nation.ensure_owned_firms(&mut factuals2, &mut market2, &mut firms_map, &mut next);
        // Attach a state-owned firm to the PublicProvision module directly.
        let owned_id = 90usize;
        firms_map.insert(owned_id, crate::game::firm::Firm::new(owned_id, "state bakery".into()));
        if let Module::PublicProvision { owned_firm, .. } = &mut nation.modules[0] {
            *owned_firm = Some(owned_id);
        }
        let b_id = nation.bureaucracy_firm.expect("internal bureaucracy firm");
        let owned_id = nation.modules[0]
            .public_provision()
            .and_then(|(_, _, _, _, owned)| owned)
            .expect("state-owned provision firm");
        for id in [b_id, owned_id] {
            let f = firms_map.get_mut(&id).unwrap();
            f.budget.input_cost = 12.0;
            f.budget.wage = 8.0;
            f.budget.sold_value = 0.0;
        }
        nation.debt = 5.0;
        nation.interest_crisis = true; // single flag
        assert!(nation.in_budgetary_crisis() && !nation.in_full_default());
        let debt_before = nation.debt;
        let minted = nation.cover_firm_losses(&mut firms_map, coin);
        assert_eq!(minted, 0.0, "no debt minted to cover firm losses in budgetary crisis");
        assert!((nation.debt - debt_before).abs() < 1e-9);

        // Control: outside crisis, losses are covered by borrowing.
        nation.interest_crisis = false;
        for id in [b_id, owned_id] {
            let f = firms_map.get_mut(&id).unwrap();
            f.budget.input_cost = 12.0;
            f.budget.wage = 8.0;
            f.budget.sold_value = 0.0;
        }
        // Drain any remitted/remaining treasury so coverage must borrow.
        let t = nation.holding(coin);
        nation.pay_out(coin, t);
        let minted = nation.cover_firm_losses(&mut firms_map, coin);
        assert!(minted > 0.0, "outside crisis loss coverage may borrow");

        // (c) pay_soldiers_bounded
        let mut soldiers = HashMap::new();
        let mut soldier = crate::game::pop::Pop::new(7);
        soldier.role = crate::game::pop::PopRole::Soldier;
        soldiers.insert(7, soldier);
        let mut wage_nation = Nation::new(5, "CrisisWages");
        wage_nation.revenue_ema = 40.0;
        wage_nation.debt = 5.0;
        wage_nation.debt_crisis = true;
        let debt_before = wage_nation.debt;
        let (_, minted) = wage_nation.pay_soldiers_bounded(
            &mut soldiers, coin, 2.0, !wage_nation.in_budgetary_crisis(),
        );
        assert_eq!(minted, 0.0, "no debt minted for soldier wages in budgetary crisis");
        assert!((wage_nation.debt - debt_before).abs() < 1e-9);
        wage_nation.debt_crisis = false;
        let (_, minted) = wage_nation.pay_soldiers_bounded(
            &mut soldiers, coin, 2.0, !wage_nation.in_budgetary_crisis(),
        );
        assert!(minted > 0.0, "outside crisis soldier wages may borrow");
    }

    #[test]
    fn apply_crises_caps_single_flag_rate_at_2x_base_and_decays_after_exit() {
        let base = 0.05 / 50.0;
        let mut nation = Nation::new(1, "RateRealm");
        nation.debt_crisis = true;
        for _ in 0..200 {
            nation.apply_crises();
        }
        assert!(
            (nation.interest_rate - base * 2.0).abs() < 1e-12,
            "single-flag budgetary crisis caps interest at 2x base, got {}",
            nation.interest_rate
        );

        // Full Default still reaches 4x base.
        nation.interest_crisis = true;
        for _ in 0..200 {
            nation.apply_crises();
        }
        assert!((nation.interest_rate - base * 4.0).abs() < 1e-12);

        // Exiting crisis: rate relaxes back toward base and never below it.
        nation.debt_crisis = false;
        nation.interest_crisis = false;
        let mut prev = nation.interest_rate;
        for _ in 0..300 {
            nation.apply_crises();
            assert!(nation.interest_rate <= prev + 1e-15);
            assert!(nation.interest_rate >= base - 1e-15);
            prev = nation.interest_rate;
        }
        assert!((nation.interest_rate - base).abs() < 1e-12, "rate returns to base, got {}", nation.interest_rate);
    }

    #[test]
    fn goodwill_disbursement_still_reachable_after_daily_ruler_dividends() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();

        let mut nation = Nation::new(1, "FlushRealm");
        nation.authority = 0.90;
        nation.legitimacy = 0.80;
        nation.revenue_ema = 10.0;
        nation.debt = 0.0;
        nation.debt_brake = 1.0;
        nation.ruler = Some(9);
        nation.push_module(Module::SalesTax {
            target: crate::game::module::GoodTarget::default(),
            rate: Price::Static(0.01),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::IncomeTax { rate: Price::Static(0.01) });
        nation.push_module(Module::PollTax {
            target: crate::game::household::HouseholdTarget::default(),
            rate: Price::Static(0.05),
            applies_to: AppliesTo::Pops,
        });
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 10.0,
            owned_firm: None,
            allow_debt: false,
        });
        for st in &mut nation.module_stats {
            st.effectiveness = 1.0;
            st.days_active = 40;
            st.revenue_ema = 5.0;
        }

        let mut pops: HashMap<usize, crate::game::pop::Pop> = HashMap::new();
        pops.insert(9, crate::game::pop::Pop::new(9));

        let buffer_target = (nation.revenue_ema * nation.personality.gov_buffer_days()).max(10.0);
        // Boom: treasury well above the reserve.
        nation.receive(coin, buffer_target * 3.0);
        // Daily ruler dividends across a full review interval.
        let mut paid_total = 0.0;
        for _ in 0..70 {
            paid_total += nation.pay_ruler_dividend(coin, &mut pops);
        }
        assert!(paid_total > 0.0, "ruler still receives surplus dividends");
        assert!(
            nation.holding(coin) >= buffer_target * Nation::RULER_DIVIDEND_RESERVE_MULT - 1e-6,
            "dividends must not drain treasury below the reserve, got {}",
            nation.holding(coin)
        );
        assert!(nation.holding(coin) > buffer_target * 1.15);

        nation.next_law_review_day = 50;
        assert!(nation.review_laws(50, 0.80, 500.0, &market, &factuals));
        assert!(
            nation.has_active_decree("GoodwillDisbursement"),
            "GoodwillDisbursement should still fire after consecutive daily ruler dividends"
        );
    }
}

#[cfg(test)]
mod tariff_should {
    use super::*;
    use crate::game::good::Good;
    use crate::game::module::{GoodTarget, Module, Price, TaxKind};
    use crate::game::trade::ExternalMarketData;

    const COIN: usize = 1;

    fn tariff(good: Option<usize>, rate: f64, import: bool, export: bool) -> Module {
        Module::Tariff { good, rate, import, export }
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
    }

    fn with_external(on: bool) -> Factuals {
        let mut factuals = Factuals::new();
        factuals.goods.insert(
            3,
            Good {
                id: 3,
                name: "bread".into(),
                class: None,
                decay_rate: 0.0,
                wear_rate: 0.0,
                decay_result: HashMap::new(),
                mass: 1.0,
                volume: 0.0,
                tags: Default::default(),
                categories: vec![],
            },
        );
        if on {
            factuals.external_market = Some(ExternalMarketData::default());
        }
        factuals
    }

    #[test]
    fn widen_the_band_by_each_covering_tariff_and_no_other() {
        let mut nation = Nation::new(1, "Kingdom");
        assert_eq!(nation.tariff_rates(3, &[]), (0.0, 0.0));
        nation.push_module(tariff(None, 0.10, true, false));
        nation.push_module(tariff(Some(3), 0.05, true, true));
        nation.push_module(tariff(Some(4), 0.30, true, true));
        let (import, export) = nation.tariff_rates(3, &[]);
        near(import, 0.15);
        near(export, 0.05);
        // Good 4 is covered by the general tariff and its own.
        near(nation.tariff_rates(4, &[]).0, 0.40);
        near(nation.tariff_rates(5, &[]).0, 0.10);
        near(nation.tariff_rates(5, &[]).1, 0.0);
    }

    #[test]
    fn hold_a_tariff_to_ninety_percent() {
        let mut nation = Nation::new(1, "Kingdom");
        nation.push_module(tariff(None, 0.8, true, true));
        nation.push_module(tariff(None, 0.8, true, true));
        assert_eq!(nation.tariff_rates(3, &[]), (0.9, 0.9));
    }

    #[test]
    fn scale_a_tariff_by_effectiveness_and_drop_a_starved_one() {
        let mut nation = Nation::new(1, "Kingdom");
        nation.push_module(tariff(None, 0.10, true, false));
        nation.module_stats[0].effectiveness = 0.5;
        near(nation.tariff_rates(3, &[]).0, 0.05);
        nation.module_stats[0].effectiveness = 0.2;
        assert_eq!(nation.tariff_rates(3, &[]), (0.0, 0.0), "under a quarter effective, nothing is collected");
    }

    #[test]
    fn book_tariff_revenue_on_the_treasury_the_day_and_the_modules() {
        let mut nation = Nation::new(1, "Kingdom");
        nation.push_module(tariff(None, 0.10, true, false));
        nation.push_module(tariff(Some(3), 0.30, true, false));
        nation.push_module(tariff(None, 0.10, false, true));
        nation.receive_tariff(COIN, 3, &[], true, 8.0);
        near(nation.holding(COIN), 8.0);
        near(nation.last_day.tariff_collected, 8.0);
        // The two import tariffs split the 8 by their rates, 1:3. The export one gets none.
        near(nation.module_stats[0].today_revenue, 2.0);
        near(nation.module_stats[1].today_revenue, 6.0);
        near(nation.module_stats[2].today_revenue, 0.0);
        nation.receive_tariff(COIN, 3, &[], true, 0.0);
        nation.receive_tariff(COIN, 3, &[], true, -1.0);
        near(nation.holding(COIN), 8.0);
        nation.receive_tariff(COIN, 3, &[], false, 2.0);
        near(nation.module_stats[2].today_revenue, 2.0);
        // It feeds the revenue average the budget reads.
        nation.update_revenue_ema(nation.last_day.tariff_collected);
        near(nation.revenue_ema, 10.0);
    }

    #[test]
    fn count_a_tariff_as_a_revenue_tax_needing_bureaucracy_and_enforcement() {
        let module = tariff(None, 0.05, true, false);
        assert!(Nation::is_revenue_tax(&module));
        assert!(Nation::module_admin_weight(&module) > 0.0);
        assert!(Nation::module_enforcement_weight(&module) > 0.0);
        let plain = Nation::new(1, "Kingdom");
        let mut taxing = Nation::new(2, "Kingdom");
        taxing.push_module(module);
        let (b0, e0) = plain.bureaucracy_needs(1000.0);
        let (b1, e1) = taxing.bureaucracy_needs(1000.0);
        assert!(b1 > b0 && e1 > e0, "a tariff needs both: {b0}->{b1}, {e0}->{e1}");
    }

    #[test]
    fn lock_out_each_tariff_by_its_scope_and_direction() {
        let keys: std::collections::HashSet<String> = [
            tariff(None, 0.1, true, false),
            tariff(None, 0.1, false, true),
            tariff(None, 0.1, true, true),
            tariff(Some(3), 0.1, true, false),
        ]
        .iter()
        .map(Module::lockout_key)
        .collect();
        assert_eq!(keys.len(), 4);
        assert_eq!(tariff(None, 0.1, true, false).lockout_key(), tariff(None, 0.9, true, false).lockout_key());
    }

    #[test]
    fn step_a_tariff_rate_with_the_other_taxes() {
        let factuals = with_external(true);
        let mut module = tariff(None, 0.10, true, false);
        assert!(tax_rate_can_step(&module, true) && tax_rate_can_step(&module, false));
        assert!(step_tax_rate(&mut module, true, &factuals).is_some());
        near(tax_static_rate(&module).unwrap(), 0.12);
        assert!(step_tax_rate(&mut module, false, &factuals).is_some());
        assert!(step_tax_rate(&mut module, false, &factuals).is_some());
        near(tax_static_rate(&module).unwrap(), 0.08);
        assert!(!tax_rate_can_step(&tariff(None, 0.50, true, false), true));
        assert!(!tax_rate_can_step(&tariff(None, 0.02, true, false), false));
    }

    fn is_import_tariff(module: &Module) -> bool {
        matches!(module, Module::Tariff { good: None, import: true, .. })
    }

    fn tariff_score_with_imbalance(nation: &Nation, factuals: &Factuals, stress: bool, trade_imbalance: f64) -> Option<f64> {
        nation
            .score_law_candidates(stress, false, true, false, trade_imbalance, factuals)
            .into_iter()
            .find(|c| is_import_tariff(&c.0))
            .map(|c| c.3)
    }

    fn tariff_score(nation: &Nation, factuals: &Factuals, stress: bool) -> Option<f64> {
        tariff_score_with_imbalance(nation, factuals, stress, 0.0)
    }

    #[test]
    fn boost_tariff_score_under_trade_deficit_except_for_free_traders() {
        let factuals = with_external(true);
        let neutral = Nation::new(1, "Neutral");
        let balanced = tariff_score_with_imbalance(&neutral, &factuals, false, 0.0).expect("candidate");
        let mild = tariff_score_with_imbalance(&neutral, &factuals, false, 0.2).expect("candidate");
        let severe = tariff_score_with_imbalance(&neutral, &factuals, false, 0.8).expect("candidate");
        near(balanced, mild);
        assert!(severe > balanced + 0.20, "severe trade deficit should boost tariff score: {balanced} -> {severe}");

        let mut free_trader = Nation::new(2, "FreeTrader");
        free_trader.personality.intervention = -0.5;
        let ft_balanced = tariff_score_with_imbalance(&free_trader, &factuals, false, 0.0).expect("candidate");
        let ft_severe = tariff_score_with_imbalance(&free_trader, &factuals, false, 0.9).expect("candidate");
        near(ft_balanced, ft_severe);
    }

    #[test]
    fn score_an_import_tariff_for_the_protectionist_over_the_free_market() {
        let factuals = with_external(true);
        let mut neutral = Nation::new(1, "Midpoint");
        let neutral_score = tariff_score(&neutral, &factuals, false).expect("a tariff candidate");
        near(neutral_score, 0.40);
        neutral.personality.intervention = 0.8;
        neutral.personality.centralization = 0.6;
        neutral.personality.aggression = 0.5;
        let protectionist = tariff_score(&neutral, &factuals, false).expect("candidate");
        near(protectionist, 0.40 + 0.45 * 0.8 + 0.20 * 0.6 + 0.10 * 0.5);
        let mut free = Nation::new(2, "Free");
        free.personality.intervention = -0.8;
        free.personality.centralization = -0.4;
        let free_score = tariff_score(&free, &factuals, false).expect("candidate");
        assert!(protectionist > neutral_score && neutral_score > free_score, "{protectionist} {neutral_score} {free_score}");
        assert!(free_score < 0.1, "a free-market ruler scores a tariff low, got {free_score}");
    }

    #[test]
    fn lift_the_tariff_score_under_fiscal_stress_for_any_ruler() {
        let factuals = with_external(true);
        let free = {
            let mut nation = Nation::new(2, "Free");
            nation.personality.intervention = -0.8;
            nation
        };
        let calm = tariff_score(&free, &factuals, false).expect("candidate");
        let stressed = tariff_score(&free, &factuals, true).expect("candidate");
        near(stressed - calm, 0.15);
    }

    #[test]
    fn offer_no_tariff_when_a_scenario_switches_trade_off() {
        let mut factuals = with_external(true);
        let nation = Nation::new(1, "Kingdom");
        assert!(tariff_score(&nation, &factuals, true).is_some(), "trade on offers a tariff");
        let off = std::env::temp_dir().join(format!("trade_off_{}_nation.toml", std::process::id()));
        std::fs::write(&off, "enabled = false\n").expect("write overlay");
        factuals.merge_external_market(&off).expect("overlay merges");
        std::fs::remove_file(&off).ok();
        assert!(factuals.external_market.is_none());
        assert!(tariff_score(&nation, &factuals, true).is_none(), "trade off offers no tariff");
    }

    #[test]
    fn offer_no_tariff_without_an_external_market_or_when_one_stands() {
        let no_world = with_external(false);
        let nation = Nation::new(1, "Kingdom");
        assert!(tariff_score(&nation, &no_world, true).is_none());
        let factuals = with_external(true);
        let mut holding = Nation::new(2, "Kingdom");
        holding.push_module(tariff(None, 0.05, true, false));
        assert!(tariff_score(&holding, &factuals, true).is_none());
        // A narrower tariff does not stand in for the general one.
        let mut narrow = Nation::new(3, "Kingdom");
        narrow.push_module(tariff(Some(3), 0.05, true, false));
        assert!(tariff_score(&narrow, &factuals, true).is_some());
    }

    /// A nation holding every other revenue tax, so a general import
    /// tariff is the one law left to enact.
    fn taxing_nation(intervention: f64, centralization: f64, aggression: f64) -> Nation {
        let mut nation = Nation::new(1, "Kingdom");
        nation.personality.intervention = intervention;
        nation.personality.centralization = centralization;
        nation.personality.aggression = aggression;
        nation.authority = 0.95;
        nation.legitimacy = 0.8;
        nation.debt_brake = 1.0;
        nation.revenue_ema = 10.0;
        nation.receive(COIN, 200.0);
        nation.push_module(Module::SalesTax {
            target: GoodTarget::default(),
            rate: Price::Static(0.05),
            kind: TaxKind::Percent,
            applies_to: crate::game::module::AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::PollTax {
            target: crate::game::household::HouseholdTarget::ADULT,
            rate: Price::Static(0.10),
            applies_to: crate::game::module::AppliesTo::Pops,
        });
        nation.push_module(Module::IncomeTax { rate: Price::Static(0.05) });
        nation.push_module(Module::Vat { rate: Price::Static(0.06) });
        nation.push_module(Module::WealthTax {
            target: GoodTarget::default(),
            rate: Price::Static(0.01),
            floor: 20.0,
            applies_to: crate::game::module::AppliesTo::Both,
        });
        nation
    }

    fn market() -> Market {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market
    }

    #[test]
    fn enact_an_import_tariff_in_review_for_a_protectionist_ruler() {
        // No goods, so no provision or ban competes with the tariff.
        let mut factuals = with_external(true);
        factuals.goods.clear();
        let mut nation = taxing_nation(0.8, 0.6, 0.5);
        assert!(nation.review_laws(100, 0.8, 1000.0, &market(), &factuals));
        assert!(nation.modules.iter().any(is_import_tariff), "the protectionist enacts the import tariff: {:?}", nation.law_history.last());
        assert_eq!(nation.modules.len(), 6);
        assert_eq!(nation.law_history.last().map(|row| row.action), Some(LawAction::Implemented));
    }

    #[test]
    fn enact_no_tariff_in_review_without_an_external_market() {
        let factuals = with_external(false);
        let mut nation = taxing_nation(0.8, 0.6, 0.5);
        nation.review_laws(100, 0.8, 1000.0, &market(), &factuals);
        assert!(!nation.modules.iter().any(is_import_tariff));
    }

    #[test]
    fn repeal_a_tariff_in_review_for_a_free_market_ruler() {
        let factuals = with_external(true);
        let mut nation = taxing_nation(-0.8, -0.3, -0.2);
        nation.push_module(tariff(None, 0.05, true, false));
        assert!(nation.review_laws(100, 0.8, 1000.0, &market(), &factuals));
        assert!(!nation.modules.iter().any(is_import_tariff), "the free-market ruler drops the tariff first");
        assert_eq!(nation.law_history.last().map(|row| row.action), Some(LawAction::Repealed));
    }

    /// A neutral (0/0/0/0) nation holding 4 modules (3 light taxes and a
    /// provision), with every admin module fully staffed.
    fn neutral_four_law_nation() -> Nation {
        let mut nation = Nation::new(1, "Kingdom");
        nation.authority = 0.95;
        nation.legitimacy = 0.8;
        nation.debt_brake = 1.0;
        nation.revenue_ema = 10.0;
        nation.receive(COIN, 200.0);
        nation.push_module(Module::SalesTax {
            target: GoodTarget::default(),
            rate: Price::Static(0.05),
            kind: TaxKind::Percent,
            applies_to: crate::game::module::AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(Module::PollTax {
            target: crate::game::household::HouseholdTarget::ADULT,
            rate: Price::Static(0.10),
            applies_to: crate::game::module::AppliesTo::Pops,
        });
        nation.push_module(Module::IncomeTax { rate: Price::Static(0.05) });
        nation.push_module(Module::PublicProvision {
            good: 3,
            pricing: crate::game::module::PublicPricing::Competitive,
            target_units: 10.0,
            owned_firm: None,
            allow_debt: false,
        });
        for st in &mut nation.module_stats {
            st.effectiveness = 1.0;
            st.days_active = 40;
            st.revenue_ema = 5.0;
        }
        nation
    }

    fn deficit_market() -> Market {
        let mut market = market();
        let mut ext = crate::game::trade::ExternalMarket::new();
        ext.trade_imbalance = 0.8;
        market.external = Some(ext);
        market
    }

    #[test]
    fn neutral_nation_with_four_laws_and_headroom_adopts_a_tariff_in_an_import_deficit() {
        let mut factuals = with_external(true);
        factuals.goods.clear();
        let mut nation = neutral_four_law_nation();
        assert_eq!(nation.modules.len(), 4);
        assert!(nation.tax_load() + 0.025 <= nation.tax_capacity(false), "headroom exists");
        assert!(nation.review_laws(100, 0.8, 1000.0, &deficit_market(), &factuals));
        assert!(nation.modules.iter().any(is_import_tariff), "{:?}", nation.law_history.last());
        assert_eq!(nation.modules.len(), 5, "no fixed law-count ceiling");
    }

    #[test]
    fn strained_bureaucracy_refuses_further_non_emergency_laws() {
        let mut factuals = with_external(true);
        factuals.goods.clear();
        let mut nation = neutral_four_law_nation();
        for st in &mut nation.module_stats {
            st.effectiveness = 0.5;
        }
        assert!(nation.admin_coverage() < Nation::ADMIN_MIN_COVERAGE);
        assert!(!nation.admin_can_support(&tariff(None, 0.05, true, false)));
        let before = nation.modules.len();
        nation.review_laws(100, 0.8, 1000.0, &deficit_market(), &factuals);
        assert_eq!(nation.modules.len(), before, "strained state enacts nothing: {:?}", nation.law_history.last());
        assert!(!nation.modules.iter().any(is_import_tariff));

        // One badly starved module alone also counts as strain.
        let mut one = neutral_four_law_nation();
        one.module_stats[0].effectiveness = 0.60;
        assert!(!one.admin_can_support(&tariff(None, 0.05, true, false)));

        // A partly strained state (0.86 coverage) takes a light tariff but refuses a
        // heavy VAT whose projected coverage falls under the 0.60 floor.
        let mut partial = neutral_four_law_nation();
        for st in &mut partial.module_stats {
            st.effectiveness = 0.86;
        }
        let vat = Module::Vat { rate: Price::Static(0.06) };
        assert!(partial.admin_can_support(&tariff(None, 0.05, true, false)));
        assert!(partial.projected_admin_coverage(&vat) < Nation::ADMIN_MIN_PROJECTED_COVERAGE);
        assert!(!partial.admin_can_support(&vat));
    }

    #[test]
    fn emergency_revenue_taxes_bypass_bureaucratic_strain_but_not_ordinary_laws() {
        let mut nation = neutral_four_law_nation();
        for st in &mut nation.module_stats {
            st.effectiveness = 0.5;
        }
        let poll = Module::PollTax {
            target: crate::game::household::HouseholdTarget::ADULT,
            rate: Price::Static(0.10),
            applies_to: crate::game::module::AppliesTo::Pops,
        };
        assert!(!nation.law_fits_capacity(&poll, false, false));
        assert!(nation.law_fits_capacity(&poll, false, true), "cheap tax under fiscal stress");
        assert!(!nation.law_fits_capacity(&Module::Vat { rate: Price::Static(0.06) }, false, true), "heavy VAT is no emergency tax");
        assert!(nation.law_fits_capacity(&Module::Vat { rate: Price::Static(0.06) }, true, true), "full default waives it");
    }

    #[test]
    fn nation_at_maximal_taxation_capacity_refuses_more_revenue_taxes() {
        let mut factuals = with_external(true);
        factuals.goods.clear();
        let mut nation = neutral_four_law_nation();
        // Raise the existing levies until the load sits at the ceiling.
        for m in nation.modules.iter_mut() {
            match m {
                Module::SalesTax { rate, .. } => *rate = Price::Static(0.12),
                Module::IncomeTax { rate } => *rate = Price::Static(0.08),
                _ => {}
            }
        }
        let cap = nation.tax_capacity(false);
        assert!(nation.tax_load() + Nation::module_tax_load(&tariff(None, 0.05, true, false)) > cap, "load {} cap {cap}", nation.tax_load());
        assert!(!nation.law_fits_capacity(&tariff(None, 0.05, true, false), false, false));
        assert!(nation.admin_can_support(&tariff(None, 0.05, true, false)), "bureaucracy is fine, only taxes are maxed");
        nation.review_laws(100, 0.8, 1000.0, &deficit_market(), &factuals);
        assert!(!nation.modules.iter().any(is_import_tariff), "maxed-out state refuses another revenue tax");
        assert!(!nation.law_history.iter().any(|row| row.action == LawAction::Implemented));
        // Non-tax laws are not blocked by tax capacity.
        let ban = Module::PublicProvision {
            good: 1,
            pricing: crate::game::module::PublicPricing::Competitive,
            target_units: 1.0,
            owned_firm: None,
            allow_debt: false,
        };
        assert!(nation.law_fits_capacity(&ban, false, false));
    }

    #[test]
    fn tax_capacity_scales_with_ruler_and_legitimacy() {
        let mut nation = Nation::new(1, "Kingdom");
        nation.legitimacy = 1.0;
        near(nation.tax_capacity(false), 0.20);
        nation.legitimacy = 0.0;
        near(nation.tax_capacity(false), 0.12);
        nation.legitimacy = 1.0;
        near(nation.tax_capacity(true), 0.25);
        nation.personality.centralization = 1.0;
        nation.personality.intervention = 1.0;
        nation.personality.aggression = 1.0;
        near(nation.tax_capacity(false), 0.33);
        near(Nation::module_tax_load(&tariff(None, 0.05, true, false)), 0.025);
        near(Nation::module_tax_load(&tariff(Some(3), 0.10, true, true)), 0.05);
    }
}

#[cfg(test)]
mod subvention_should {
    use super::*;
    use crate::game::good::Good;
    use crate::game::module::{GoodTarget, Module, Price, TaxKind};
    use crate::game::trade::ExternalMarketData;

    const COIN: usize = 1;

    fn tariff(good: Option<usize>, import: bool, export: bool) -> Module {
        Module::Tariff { good, rate: 0.10, import, export }
    }
    fn subvention(good: Option<usize>, import: bool, export: bool) -> Module {
        Module::Subvention { good, rate: 0.10, import, export }
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
    }

    fn world(external: bool) -> Factuals {
        let mut factuals = Factuals::new();
        for (id, name) in [(1usize, "wheat"), (3, "bread")] {
            factuals.goods.insert(
                id,
                Good {
                    id,
                    name: name.into(),
                    class: None,
                    decay_rate: 0.0,
                    wear_rate: 0.0,
                    decay_result: HashMap::new(),
                    mass: 1.0,
                    volume: 0.0,
                    tags: Default::default(),
                    categories: vec![],
                },
            );
        }
        if external {
            factuals.external_market = Some(ExternalMarketData::default());
        }
        factuals
    }

    fn candidates(nation: &Nation, factuals: &Factuals, imbalance: f64) -> Vec<(Module, String, f64, f64)> {
        nation
            .score_law_candidates(false, false, false, true, imbalance, factuals)
            .into_iter()
            .filter(|c| matches!(c.0, Module::Subvention { .. }))
            .collect()
    }

    #[test]
    fn conflict_only_for_the_same_specific_good_and_direction() {
        let both = |a: &Module, b: &Module| {
            let ab = conflicts_with_trade_module(a, b);
            assert_eq!(ab, conflicts_with_trade_module(b, a), "the rule is symmetric");
            ab
        };
        // An import tariff on bread bars an import subvention on bread...
        assert!(both(&tariff(Some(3), true, false), &subvention(Some(3), true, false)));
        // ...but not an export one, nor one on another good.
        assert!(!both(&tariff(Some(3), true, false), &subvention(Some(3), false, true)));
        assert!(!both(&tariff(Some(3), true, false), &subvention(Some(4), true, false)));
        assert!(!both(&tariff(Some(3), false, true), &subvention(Some(3), true, false)));
        assert!(both(&tariff(Some(3), false, true), &subvention(Some(3), false, true)));
        // A two-way law overlaps a one-way law of either direction.
        assert!(both(&tariff(Some(3), true, true), &subvention(Some(3), false, true)));
        assert!(both(&tariff(Some(3), true, false), &subvention(Some(3), true, true)));
        // A blanket tariff does not block a specific subvention, nor the reverse, nor a blanket one.
        assert!(!both(&tariff(None, true, true), &subvention(Some(3), true, true)));
        assert!(!both(&tariff(Some(3), true, true), &subvention(None, true, true)));
        assert!(!both(&tariff(None, true, true), &subvention(None, true, true)));
        // Two tariffs, or two subventions, never conflict with each other.
        assert!(!both(&tariff(Some(3), true, false), &tariff(Some(3), true, false)));
        assert!(!both(&subvention(Some(3), true, false), &subvention(Some(3), true, false)));
        // Nor does anything else.
        assert!(!both(&Module::IncomeTax { rate: Price::Static(0.1) }, &subvention(Some(3), true, true)));
    }

    #[test]
    fn refuse_to_enact_a_conflicting_law_either_way_round() {
        let mut nation = Nation::new(1, "Kingdom");
        assert!(nation.try_push_module(tariff(Some(3), true, false)));
        assert!(!nation.try_push_module(subvention(Some(3), true, false)));
        nation.push_module(subvention(Some(3), true, true));
        assert_eq!(nation.modules.len(), 1, "push_module drops a conflicting law");
        assert!(nation.try_push_module(subvention(Some(3), false, true)));
        assert!(nation.try_push_module(subvention(None, true, false)));
        assert_eq!(nation.modules.len(), 3);
        assert_eq!(nation.module_stats.len(), 3);
        assert!(!nation.try_push_module(tariff(Some(3), false, true)));
        assert!(nation.has_conflicting_trade_module(&tariff(Some(3), false, true)));
        assert!(!nation.has_conflicting_trade_module(&tariff(Some(4), true, true)));
    }

    #[test]
    fn sum_the_covering_subventions_scale_and_cap_them() {
        let mut nation = Nation::new(1, "Kingdom");
        assert_eq!(nation.subvention_rates(3, &[]), (0.0, 0.0));
        nation.push_module(subvention(None, true, false));
        nation.push_module(Module::Subvention { good: Some(3), rate: 0.05, import: true, export: true });
        nation.push_module(subvention(Some(4), true, true));
        let (import, export) = nation.subvention_rates(3, &[]);
        near(import, 0.15);
        near(export, 0.05);
        near(nation.subvention_rates(5, &[]).0, 0.10);
        nation.module_stats[0].effectiveness = 0.5;
        near(nation.subvention_rates(3, &[]).0, 0.05 + 0.05);
        nation.module_stats[0].effectiveness = 0.2;
        near(nation.subvention_rates(3, &[]).0, 0.05, );
        let mut big = Nation::new(2, "Big");
        big.push_module(Module::Subvention { good: None, rate: 0.8, import: true, export: true });
        big.push_module(Module::Subvention { good: None, rate: 0.8, import: true, export: true });
        assert_eq!(big.subvention_rates(3, &[]), (0.9, 0.9));
    }

    #[test]
    fn pay_only_the_coin_the_treasury_holds_and_charge_the_module() {
        let mut nation = Nation::new(1, "Kingdom");
        nation.push_module(subvention(Some(3), true, false));
        nation.push_module(Module::Subvention { good: None, rate: 0.30, import: true, export: false });
        nation.receive(COIN, 10.0);
        // Costs split by effective rate, 0.10 to 0.30.
        near(nation.pay_subvention(COIN, 3, &[], true, 4.0), 4.0);
        near(nation.holding(COIN), 6.0);
        near(nation.module_stats[0].today_cost, 1.0);
        near(nation.module_stats[1].today_cost, 3.0);
        near(nation.last_day.subvention_paid, 4.0);
        // A payment is capped at what is held: nothing is printed.
        near(nation.pay_subvention(COIN, 3, &[], true, 50.0), 6.0);
        near(nation.holding(COIN), 0.0);
        near(nation.pay_subvention(COIN, 3, &[], true, 5.0), 0.0);
        near(nation.last_day.subvention_paid, 10.0);
        assert!(nation.last_day.expenses() >= 10.0, "paid subvention is spending");
        // A direction no law pays is charged to nothing.
        nation.receive(COIN, 1.0);
        let before: f64 = nation.module_stats.iter().map(|s| s.today_cost).sum();
        nation.pay_subvention(COIN, 3, &[], false, 1.0);
        near(nation.module_stats.iter().map(|s| s.today_cost).sum::<f64>(), before);
    }

    #[test]
    fn treat_a_subvention_as_a_provision_not_a_revenue_tax() {
        let module = subvention(Some(3), true, false);
        assert!(Nation::is_provision_law(&module));
        assert!(Nation::is_provision_law(&Module::PublicProvision {
            good: 3,
            pricing: PublicPricing::Competitive,
            target_units: 1.0,
            owned_firm: None,
            allow_debt: false,
        }));
        assert!(!Nation::is_provision_law(&tariff(Some(3), true, false)));
        assert!(!Nation::is_revenue_tax(&module));
        let mut nation = Nation::new(1, "Kingdom");
        nation.push_module(module);
        near(nation.tax_load(), 0.0);
        // It is spending: the review never steps its rate like a tax.
        assert!(!tax_rate_can_step(&subvention(None, true, false), true));
        assert!(!tax_rate_can_step(&subvention(None, true, false), false));
    }

    #[test]
    fn close_a_subvention_with_the_other_spending_laws_on_default() {
        let mut nation = Nation::new(1, "CollapseRealm");
        nation.debt = 500.0;
        nation.debt_crisis = true;
        nation.interest_crisis = true;
        nation.push_module(Module::SalesTax {
            target: GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(subvention(Some(3), true, false));
        nation.complete_default(100);
        assert_eq!(nation.modules.len(), 1, "only the revenue tax stays");
        assert!(Nation::is_revenue_tax(&nation.modules[0]));
        assert!(nation.law_history.last().unwrap().summary.contains("closed 1 spending law(s)"));
    }

    #[test]
    fn offer_subventions_only_with_an_external_market() {
        let mut nation = Nation::new(1, "Interventionist");
        nation.personality.intervention = 0.6;
        assert!(candidates(&nation, &world(false), 0.0).is_empty(), "no external market, no border law");
        let found = candidates(&nation, &world(true), 0.0);
        assert_eq!(found.len(), 1);
        assert!(matches!(found[0].0, Module::Subvention { good: Some(3), import: true, export: false, .. }));
        near(found[0].3, 0.30 + 0.45 * 0.6);
    }

    #[test]
    fn score_a_staple_import_subvention_for_the_interventionist_only() {
        let factuals = world(true);
        let mut nation = Nation::new(1, "Midpoint");
        assert!(candidates(&nation, &factuals, 0.0).is_empty(), "a neutral ruler does not subsidize");
        nation.personality.intervention = 0.2;
        let mild = candidates(&nation, &factuals, 0.0)[0].3;
        nation.personality.intervention = 0.9;
        let keen = candidates(&nation, &factuals, 0.0)[0].3;
        assert!(keen > mild);
        // Coin already draining out: no more import subsidy.
        assert!(candidates(&nation, &factuals, 0.6).is_empty());
        // Already paid on bread: it moves on to the next staple, then to none.
        nation.push_module(subvention(Some(3), true, false));
        let next = candidates(&nation, &factuals, 0.0);
        assert!(matches!(next[0].0, Module::Subvention { good: Some(1), .. }));
        nation.push_module(subvention(Some(1), true, false));
        assert!(candidates(&nation, &factuals, 0.0).is_empty());
    }

    #[test]
    fn score_a_blanket_export_subvention_for_the_mercantilist_and_lift_it_in_deficit() {
        let factuals = world(true);
        let mut nation = Nation::new(1, "Mercantile");
        nation.personality.centralization = 0.5;
        nation.personality.aggression = 0.5;
        let score = |n: &Nation, imbalance: f64| {
            candidates(n, &factuals, imbalance)
                .into_iter()
                .find(|c| matches!(c.0, Module::Subvention { good: None, export: true, .. }))
                .map(|c| c.3)
        };
        near(score(&nation, 0.0).unwrap(), 0.30 + 0.30 * 0.5 + 0.20 * 0.5);
        assert!(score(&nation, 0.8).unwrap() > score(&nation, 0.0).unwrap() + 0.1);
        nation.personality.aggression = 0.0;
        assert!(score(&nation, 0.0).is_none(), "a peaceable ruler does not");
        nation.personality.aggression = 0.5;
        nation.push_module(subvention(None, false, true));
        assert!(score(&nation, 0.0).is_none(), "not offered again once held");
    }

    #[test]
    fn repeal_a_subvention_in_budgetary_crisis_like_any_spending_law() {
        let coin = 0usize;
        let mut market = Market::new(1);
        market.currencies.push(coin);
        let factuals = Factuals::new();
        let mut nation = Nation::new(1, "CrisisRealm");
        nation.authority = 0.90;
        nation.legitimacy = 0.80;
        nation.revenue_ema = 20.0;
        nation.debt_crisis = true;
        // The state keeps at least one law, so a tax stands beside the subvention.
        nation.push_module(Module::SalesTax {
            target: GoodTarget::default(),
            rate: Price::Static(0.10),
            kind: TaxKind::Percent,
            applies_to: AppliesTo::Both,
            bureaucracy_cost: 0.0,
        });
        nation.push_module(subvention(Some(3), true, false));
        nation.module_stats[0].days_active = 40;
        nation.module_stats[1].days_active = 40;
        nation.module_stats[1].cost_ema = 5.0;
        nation.next_law_review_day = 50;
        assert!(nation.review_laws(50, 0.80, 200.0, &market, &factuals));
        assert!(
            !nation.modules.iter().any(|m| matches!(m, Module::Subvention { .. })),
            "a crisis closes a spending law, a subvention included"
        );
        assert_eq!(nation.law_history.last().unwrap().action, LawAction::Repealed);
    }

    #[test]
    fn describe_a_subvention() {
        let factuals = world(true);
        let text = describe_module(&subvention(Some(3), true, false), &factuals);
        assert!(text.contains("Subvention") && text.contains("import") && text.contains("10.0%"), "{text}");
    }
}
