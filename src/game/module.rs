//! Pluggable modules an institution or a government can carry.
//!
//! A module is added or removed. It is not baked into the host. A produce
//! module makes any good and may sell it. A services module attaches a
//! process; each output of that process may carry a price. Research turns
//! hired time into experience.

use serde::Deserialize;

/// A unit a price can be counted in.
///
/// The final price is the amount times the value of the unit.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceUnit {
    /// The coin cost of one day's basic needs, see [`crate::game::pop::Pop::day_savings`].
    DaysNeeds,
}

/// How a module prices a good.
///
/// Absent on the module means free. A number is a static price. A table is
/// an amount times a unit: `{ amount = 0.5, unit = "days_needs" }`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Price {
    /// A fixed coin amount per unit.
    Static(f64),
    /// An amount times a unit. `amount` defaults to 1.
    Unit {
        #[serde(default = "one")]
        amount: f64,
        unit: PriceUnit,
    },
}

impl Price {
    /// The coin price, given the value of one day's needs.
    ///
    /// A static price returns itself. A unit price is `amount` times the
    /// unit's value. A non-positive result is `None`.
    pub fn resolve(&self, days_needs: f64) -> Option<f64> {
        let price = match self {
            Self::Static(amount) => *amount,
            Self::Unit { amount, unit: PriceUnit::DaysNeeds } => amount * days_needs,
        };
        if price > 0.0 && price.is_finite() {
            Some(price)
        } else {
            None
        }
    }
}

/// One output of a services process and the price it sells at, if any.
///
/// No price means the output is given free.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PricedOutput {
    /// The good.
    pub good: usize,
    /// Absent means free. A number is static. A table is an amount times a unit.
    #[serde(default)]
    pub price: Option<Price>,
}

/// Who a tax or ban applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppliesTo {
    #[default]
    Both,
    Pops,
    Firms,
}

/// Whether a sales tax is a flat amount or a percent of the sale value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaxKind {
    #[default]
    Percent,
    Flat,
}

/// A reusable target for goods, usable by taxes, bans, charters, and similar modules.
///
/// Empty lists match everything. Non-empty `goods` or `categories` is an OR.
/// Non-empty `require_categories` is an AND filter on top of that.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
pub struct GoodTarget {
    /// Specific goods that match (OR with categories).
    #[serde(default)]
    pub goods: Vec<usize>,
    /// Categories that match (OR with goods).
    #[serde(default)]
    pub categories: Vec<String>,
    /// If non-empty, the good must also belong to every category listed here.
    #[serde(default)]
    pub require_categories: Vec<String>,
}

impl GoodTarget {
    /// Whether `good_id` with the given categories matches this target.
    ///
    /// Empty `goods` and `categories` match everything before the require filter.
    /// `require_categories` must all be present when non-empty.
    pub fn matches(&self, good_id: usize, good_categories: &[String]) -> bool {
        let or_match = if self.goods.is_empty() && self.categories.is_empty() {
            true
        } else {
            self.goods.contains(&good_id)
                || self.categories.iter().any(|c| good_categories.contains(c))
        };
        if !or_match {
            return false;
        }
        self.require_categories.iter().all(|c| good_categories.contains(c))
    }
}

/// How a public provision prices its resale.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicPricing {
    /// Quote like a normal firm.
    Competitive,
    /// Fixed margin over cost (positive or negative).
    Margin(f64),
    /// Specific price.
    Fixed(Price),
    /// Given free.
    Free,
}

/// A piece an institution or a government can carry.
///
/// Add one to give the host that function. Remove it to take the function
/// away. A host with none of these does none of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Module {
    /// Produces any good and may sell it.
    ///
    /// `charity` is the old name and still loads.
    #[serde(alias = "charity")]
    Produce {
        /// The good made.
        good: usize,
        /// Absent means free. A number is static. A table is an amount times a unit.
        #[serde(default)]
        price: Option<Price>,
        /// Coin per household the buyer keeps before it spends on a priced good.
        #[serde(default = "ten")]
        wealth_per_household: f64,
    },
    /// A process the host runs. Each output may carry a price, like produce.
    Services {
        /// An [`crate::game::process::ProcessTag::Institution`] process.
        process: usize,
        /// Prices for the process outputs. An output with no row is free.
        #[serde(default)]
        outputs: Vec<PricedOutput>,
        /// Units aimed for each day per household, when the process does not say.
        #[serde(default = "one")]
        per_household: f64,
    },
    /// Turns hired time into unfocused research.
    Research {
        /// Experience one unit of hired time makes. Finite and `>= 0`.
        #[serde(default = "research_rate")]
        per_time: f64,
    },
    /// Pays out coin above a reserve so the host does not pool wealth.
    /// Absent means no festival.
    Festival {
        /// Coin per believer household the host keeps. Finite and `>= 0`.
        #[serde(default = "ten")]
        reserve_per_household: f64,
        /// Coin paid per recipient household when the festival fires.
        #[serde(default = "ten")]
        per_household: f64,
    },
    /// A sales tax on a [`GoodTarget`].
    ///
    /// Collected from sellers after the market day into a tax bag.
    /// Enforcement cost is stubbed for later (bureaucracy + legitimacy).
    SalesTax {
        /// Which goods the tax hits. Empty matches all.
        target: GoodTarget,
        /// Rate. For Percent this is a share (0.1 = 10%). For Flat this is
        /// coin per unit sold. Resolved via [`Price::resolve`] when a unit
        /// price is used.
        rate: Price,
        /// Flat amount per unit or percent of sale value.
        ///
        /// The module tag is already `kind`, so the tax form serializes as `tax_kind`.
        #[serde(default, rename = "tax_kind")]
        kind: TaxKind,
        /// Who pays: pops, firms, or both.
        #[serde(default)]
        applies_to: AppliesTo,
        /// Stub: bureaucracy / enforcement cost in time or coin. Currently
        /// recorded but not applied. Later scaled by legitimacy/stability.
        #[serde(default)]
        bureaucracy_cost: f64,
    },
    /// Only listed actors may sell goods matching the target.
    ///
    /// Offers from anyone else are dropped before matching.
    /// Empty holders means no one may sell it (same as a ban).
    Charter {
        /// Goods that require the charter.
        target: GoodTarget,
        /// Actors allowed to sell them.
        #[serde(default)]
        holders: Vec<crate::game::actor::Actor>,
    },
    /// Only one actor may sell goods matching the target.
    ///
    /// Exclusive version of [`Self::Charter`].
    MonopolyCharter {
        /// Goods under the monopoly.
        target: GoodTarget,
        /// The sole allowed seller.
        holder: crate::game::actor::Actor,
    },
    /// Bans goods matching a [`GoodTarget`] from being sold or bought.
    ///
    /// Matching should refuse them. Enforcement cost stubbed.
    Ban {
        /// Which goods are banned. Empty matches all.
        target: GoodTarget,
        /// Stub enforcement cost.
        #[serde(default)]
        bureaucracy_cost: f64,
    },
    /// A wealth tax: percent of property value above a floor.
    ///
    /// Value is holdings at market price, excluding time and untradeables.
    /// Floor is coin per household (pops) or a flat coin amount (firms).
    /// Prevents starving actors out.
    WealthTax {
        /// Which holdings count. Empty matches all goods.
        #[serde(default)]
        target: GoodTarget,
        /// Share of wealth above the floor. 0.01 = 1%.
        rate: Price,
        /// Coin exempt per household (pops) or flat exempt (firms).
        #[serde(default)]
        floor: f64,
        /// Who pays.
        #[serde(default)]
        applies_to: AppliesTo,
    },
    /// An income tax on wages received.
    ///
    /// Charges rate × `pop.records.owner_pay` (owner wage + dividend
    /// paid that day). Distinct from sales tax, which hits goods.
    /// Firms are not charged; this is earned income on pops.
    IncomeTax {
        /// Share of wages received.
        rate: Price,
    },
    /// A VAT on firms: rate × (output value − input cost).
    ///
    /// Uses the day's production value, not sales. Already scaled by
    /// the runs the firm actually did. Only firms pay it.
    Vat {
        /// Share of value added.
        rate: Price,
    },
    /// A tax per live birth (survived infant mortality) in a pop.
    ///
    /// Charged on [`crate::game::household::Household::live_births`]
    /// times household count. Population-growth tax.
    BabyTax {
        /// Coin per live birth.
        rate: Price,
    },
    /// A poll tax charged per matching person in a pop.
    ///
    /// `target` selects age and/or sex bands via [`HouseholdTarget`].
    /// Empty target matches everyone. Collected into the pop's tax bag.
    PollTax {
        /// Who is counted. Empty = all people.
        #[serde(default = "default_poll_target")]
        target: crate::game::household::HouseholdTarget,
        /// Coin per matching person per day.
        rate: Price,
        /// Who pays. Firms are ignored; poll is pop-only.
        #[serde(default)]
        applies_to: AppliesTo,
    },
    /// Buys a good from the market early in the day and resells it.
    ///
    /// Price-insensitive on the buy side (meets a quantity target).
    /// Resale pricing is set by `pricing`. If `allow_debt` the nation
    /// can print coin to cover a shortfall.
    PublicProvision {
        /// The good provided.
        good: usize,
        /// Units the nation tries to have available today.
        target_units: f64,
        /// How the resale is priced.
        pricing: PublicPricing,
        /// Whether shortfalls can be covered by printing debt.
        #[serde(default)]
        allow_debt: bool,
        /// Firm the nation owns and controls for this provision.
        /// `None` means buy-from-private and resell. `Some` means the
        /// nation creates or already owns that firm and covers its losses.
        #[serde(default)]
        owned_firm: Option<usize>,
    },
    /// A tariff on goods crossing the border.
    ///
    /// Widens the price band around the external price, see
    /// [`crate::game::trade::PriceBand`], and collects `rate` of the external
    /// value of each unit traded, from the trader at the border, into the
    /// treasury. `good` names one good, or `None` for every tradeable good. `import`
    /// and `export` say which direction it hits. The rate is a share, so 0.1 is
    /// 10%, and it is scaled by the module's administrative effectiveness.
    /// A revenue module: it needs both bureaucracy and enforcement.
    Tariff {
        /// The good taxed, or `None` for all tradeable goods.
        #[serde(default)]
        good: Option<usize>,
        /// Share of the external value.
        rate: f64,
        /// Whether imports pay it.
        #[serde(default = "yes")]
        import: bool,
        /// Whether exports pay it.
        #[serde(default)]
        export: bool,
    },
    /// A subvention on goods crossing the border: the mirror of [`Module::Tariff`].
    ///
    /// Where a tariff takes coin from a trader at the border, a subvention pays
    /// the trader out of the treasury, `rate` of the external value of each unit
    /// traded, so it narrows the price band the other way, see
    /// [`crate::game::trade::PriceBand`]. `good` names one good, or `None` for every
    /// tradeable good; `import` and `export` say which direction it pays.
    /// The rate is a share and is scaled by the module's administrative
    /// effectiveness. It is a provision (spending) law, not a revenue tax: the
    /// treasury pays only the coin it holds, never prints any. A specific tariff
    /// and a specific subvention on the same good and direction cannot stand
    /// together, see [`crate::game::nation::conflicts_with_trade_module`].
    Subvention {
        /// The good paid on, or `None` for all tradeable goods.
        #[serde(default)]
        good: Option<usize>,
        /// Share of the external value.
        rate: f64,
        /// Whether imports are paid.
        #[serde(default = "yes")]
        import: bool,
        /// Whether exports are paid.
        #[serde(default)]
        export: bool,
    },
}

fn yes() -> bool {
    true
}

fn one() -> f64 {
    1.0
}
fn ten() -> f64 {
    10.0
}
fn research_rate() -> f64 {
    0.05
}
fn default_poll_target() -> crate::game::household::HouseholdTarget {
    crate::game::household::HouseholdTarget::ANY
}

impl Module {
    /// The produce module, if this is one: good, price, wealth line.
    pub fn produce(&self) -> Option<(usize, Option<&Price>, f64)> {
        match self {
            Self::Produce { good, price, wealth_per_household } => {
                Some((*good, price.as_ref(), *wealth_per_household))
            }
            _ => None,
        }
    }

    /// The services module, if this is one: process, output prices, per household.
    pub fn services(&self) -> Option<(usize, &[PricedOutput], f64)> {
        match self {
            Self::Services { process, outputs, per_household } => {
                Some((*process, outputs.as_slice(), *per_household))
            }
            _ => None,
        }
    }

    /// The research module, if this is one.
    pub fn research(&self) -> Option<f64> {
        match self {
            Self::Research { per_time } => Some(*per_time),
            _ => None,
        }
    }

    /// The festival module, if this is one: reserve per household, pay per household.
    pub fn festival(&self) -> Option<(f64, f64)> {
        match self {
            Self::Festival { reserve_per_household, per_household } => {
                Some((*reserve_per_household, *per_household))
            }
            _ => None,
        }
    }

    /// The sales tax module, if this is one.
    pub fn sales_tax(&self) -> Option<(&GoodTarget, &Price, TaxKind, AppliesTo, f64)> {
        match self {
            Self::SalesTax { target, rate, kind, applies_to, bureaucracy_cost } => {
                Some((target, rate, *kind, *applies_to, *bureaucracy_cost))
            }
            _ => None,
        }
    }

    /// The charter module, if this is one.
    pub fn charter(&self) -> Option<(&GoodTarget, &[crate::game::actor::Actor])> {
        match self {
            Self::Charter { target, holders } => Some((target, holders.as_slice())),
            _ => None,
        }
    }

    /// The monopoly charter module, if this is one.
    pub fn monopoly_charter(&self) -> Option<(&GoodTarget, crate::game::actor::Actor)> {
        match self {
            Self::MonopolyCharter { target, holder } => Some((target, *holder)),
            _ => None,
        }
    }

    /// The tariff module, if this is one: good, rate, imports, exports.
    pub fn tariff(&self) -> Option<(Option<usize>, f64, bool, bool)> {
        match self {
            Self::Tariff { good, rate, import, export } => Some((*good, *rate, *import, *export)),
            _ => None,
        }
    }

    /// The subvention module, if this is one: good, rate, imports, exports.
    pub fn subvention(&self) -> Option<(Option<usize>, f64, bool, bool)> {
        match self {
            Self::Subvention { good, rate, import, export } => Some((*good, *rate, *import, *export)),
            _ => None,
        }
    }

    /// The ban module, if this is one.
    pub fn ban(&self) -> Option<(&GoodTarget, f64)> {
        match self {
            Self::Ban { target, bureaucracy_cost } => Some((target, *bureaucracy_cost)),
            _ => None,
        }
    }

    /// The wealth tax module, if this is one.
    pub fn wealth_tax(&self) -> Option<(&GoodTarget, &Price, f64, AppliesTo)> {
        match self {
            Self::WealthTax { target, rate, floor, applies_to } => Some((target, rate, *floor, *applies_to)),
            _ => None,
        }
    }

    /// The income tax module, if this is one.
    pub fn income_tax(&self) -> Option<&Price> {
        match self {
            Self::IncomeTax { rate } => Some(rate),
            _ => None,
        }
    }

    /// The VAT module, if this is one.
    pub fn vat(&self) -> Option<&Price> {
        match self {
            Self::Vat { rate } => Some(rate),
            _ => None,
        }
    }

    /// The baby tax module, if this is one.
    pub fn baby_tax(&self) -> Option<&Price> {
        match self {
            Self::BabyTax { rate } => Some(rate),
            _ => None,
        }
    }

    /// The poll tax module, if this is one.
    pub fn poll_tax(&self) -> Option<(crate::game::household::HouseholdTarget, &Price, AppliesTo)> {
        match self {
            Self::PollTax { target, rate, applies_to } => Some((*target, rate, *applies_to)),
            _ => None,
        }
    }

    /// The public provision module, if this is one.
    pub fn public_provision(&self) -> Option<(usize, f64, &PublicPricing, bool, Option<usize>)> {
        match self {
            Self::PublicProvision { good, target_units, pricing, allow_debt, owned_firm } => {
                Some((*good, *target_units, pricing, *allow_debt, *owned_firm))
            }
            _ => None,
        }
    }

    /// # Feature Key
    ///
    /// The stable feature key this module requires to be open.
    ///
    /// Checked against the tech tree with
    /// [`crate::game::techtree::TechTree::is_feature_open`]. The root tech
    /// lists the ones that are open from day 1. Returns the key.
    pub fn feature_key(&self) -> &'static str {
        match self {
            Self::Produce { .. } => "module:produce",
            Self::Services { .. } => "module:services",
            Self::Research { .. } => "module:research",
            Self::Festival { .. } => "module:festival",
            Self::SalesTax { .. } => "module:sales_tax",
            Self::Charter { .. } => "module:charter",
            Self::MonopolyCharter { .. } => "module:monopoly_charter",
            Self::Ban { .. } => "module:ban",
            Self::WealthTax { .. } => "module:wealth_tax",
            Self::IncomeTax { .. } => "module:income_tax",
            Self::Vat { .. } => "module:vat",
            Self::BabyTax { .. } => "module:baby_tax",
            Self::PollTax { .. } => "module:poll_tax",
            Self::PublicProvision { .. } => "module:public_provision",
            Self::Tariff { .. } => "module:tariff",
            Self::Subvention { .. } => "module:subvention",
        }
    }

    /// Stable identifier for per-law soft lockouts (re-enacting or repealing
    /// the same law within its cooldown window).
    pub fn lockout_key(&self) -> String {
        fn target_key(target: &GoodTarget) -> String {
            if !target.goods.is_empty() {
                let mut goods = target.goods.clone();
                goods.sort_unstable();
                goods.dedup();
                let parts: Vec<String> = goods.iter().map(|g| g.to_string()).collect();
                format!("g{}", parts.join(","))
            } else if !target.categories.is_empty() {
                let mut cats = target.categories.clone();
                cats.sort();
                cats.dedup();
                format!("c{}", cats.join(","))
            } else {
                "all".to_string()
            }
        }
        match self {
            Self::SalesTax { target, .. } => format!("SalesTax:{}", target_key(target)),
            Self::IncomeTax { .. } => "IncomeTax".to_string(),
            Self::PollTax { .. } => "PollTax".to_string(),
            Self::BabyTax { .. } => "BabyTax".to_string(),
            Self::Vat { .. } => "Vat".to_string(),
            Self::WealthTax { .. } => "WealthTax".to_string(),
            Self::PublicProvision { good, .. } => format!("PublicProvision:{good}"),
            Self::Ban { target, .. } => format!("Ban:{}", target_key(target)),
            Self::Charter { target, .. } => format!("Charter:{}", target_key(target)),
            Self::MonopolyCharter { target, .. } => format!("MonopolyCharter:{}", target_key(target)),
            Self::Produce { good, .. } => format!("Produce:{good}"),
            Self::Services { process, .. } => format!("Services:{process}"),
            Self::Research { .. } => "Research".to_string(),
            Self::Festival { .. } => "Festival".to_string(),
            Self::Tariff { good, import, export, .. } => {
                let scope = good.map_or("all".to_string(), |g| format!("g{g}"));
                let dir = match (import, export) {
                    (true, true) => "both",
                    (true, false) => "import",
                    (false, true) => "export",
                    (false, false) => "none",
                };
                format!("Tariff:{scope}:{dir}")
            }
            Self::Subvention { good, import, export, .. } => {
                let scope = good.map_or("all".to_string(), |g| format!("g{g}"));
                let dir = match (import, export) {
                    (true, true) => "both",
                    (true, false) => "import",
                    (false, true) => "export",
                    (false, false) => "none",
                };
                format!("Subvention:{scope}:{dir}")
            }
        }
    }
}

#[cfg(test)]
mod module_should {
    use super::*;
    use crate::game::actor::Actor;
    use crate::game::household::HouseholdTarget;
    use crate::game::nation::Nation;
    use crate::game::tech::Technology;
    use crate::game::techtree::{TechState, TechTree};
    use std::collections::BTreeMap;

    fn rate() -> Price {
        Price::Static(0.1)
    }

    fn target() -> GoodTarget {
        GoodTarget::default()
    }

    /// One of every module variant, with the feature key it must report.
    fn samples() -> Vec<(Module, &'static str)> {
        vec![
            (Module::Produce { good: 1, price: None, wealth_per_household: 10.0 }, "module:produce"),
            (Module::Services { process: 1, outputs: vec![], per_household: 1.0 }, "module:services"),
            (Module::Research { per_time: 0.05 }, "module:research"),
            (Module::Festival { reserve_per_household: 10.0, per_household: 10.0 }, "module:festival"),
            (Module::SalesTax { target: target(), rate: rate(), kind: TaxKind::Percent, applies_to: AppliesTo::Both, bureaucracy_cost: 0.0 }, "module:sales_tax"),
            (Module::Charter { target: target(), holders: vec![] }, "module:charter"),
            (Module::MonopolyCharter { target: target(), holder: Actor::Firm(1) }, "module:monopoly_charter"),
            (Module::Ban { target: target(), bureaucracy_cost: 0.0 }, "module:ban"),
            (Module::WealthTax { target: target(), rate: rate(), floor: 0.0, applies_to: AppliesTo::Both }, "module:wealth_tax"),
            (Module::IncomeTax { rate: rate() }, "module:income_tax"),
            (Module::Vat { rate: rate() }, "module:vat"),
            (Module::BabyTax { rate: rate() }, "module:baby_tax"),
            (Module::PollTax { target: HouseholdTarget::ANY, rate: rate(), applies_to: AppliesTo::Pops }, "module:poll_tax"),
            (Module::PublicProvision { good: 1, target_units: 1.0, pricing: PublicPricing::Free, allow_debt: false, owned_firm: None }, "module:public_provision"),
            (Module::Tariff { good: None, rate: 0.1, import: true, export: false }, "module:tariff"),
            (Module::Subvention { good: None, rate: 0.1, import: true, export: false }, "module:subvention"),
        ]
    }

    #[test]
    fn every_module_reports_its_feature_key() {
        for (module, key) in samples() {
            assert_eq!(module.feature_key(), key, "{module:?}");
        }
    }

    #[test]
    fn gated_push_respects_open_and_locked_keys() {
        let mut tree = TechTree::new();
        let mut root = Technology::new(100, "root", 0.0, &[]);
        root.start = true;
        // Open a handful that exist today.
        root.features = vec![
            "module:sales_tax".into(),
            "module:ban".into(),
            "module:produce".into(),
            "module:tariff".into(),
        ];
        // Lock the rest behind a non-start tech.
        let mut locked = Technology::new(101, "locked", 100.0, &["governance"]);
        locked.features = vec![
            "module:services".into(),
            "module:research".into(),
            "module:festival".into(),
            "module:charter".into(),
            "module:monopoly_charter".into(),
            "module:wealth_tax".into(),
            "module:income_tax".into(),
            "module:vat".into(),
            "module:baby_tax".into(),
            "module:poll_tax".into(),
            "module:public_provision".into(),
            "module:subvention".into(),
        ];
        tree.insert_techs(BTreeMap::from([(100, root), (101, locked)])).unwrap();

        let empty = TechState::default();
        let holders = [&empty];
        let mut nation = Nation::new(1, "test");

        for (module, key) in samples() {
            let open = tree.is_feature_open(key, &holders);
            let before = nation.modules.len();
            let pushed = nation.try_push_module_if_open(module, &tree, &holders);
            assert_eq!(pushed, open, "key {key}");
            if open {
                assert_eq!(nation.modules.len(), before + 1);
            } else {
                assert_eq!(nation.modules.len(), before);
            }
        }

        // Knowing the locked tech opens the rest.
        let mut known = TechState::default();
        known.unlocked.insert(101);
        let holders = [&known];
        for (module, key) in samples() {
            assert!(tree.is_feature_open(key, &holders), "{key}");
            assert!(nation.try_push_module_if_open(module, &tree, &holders), "{key}");
        }
    }
}
