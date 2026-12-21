//! Tests for the nation.

use std::collections::HashMap;

use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::module::{AppliesTo, PublicPricing};
use crate::game::good::Good;
use crate::game::module::{GoodTarget, Module, Price, TaxKind};
use crate::game::trade::ExternalMarketData;

use super::helpers::*;
use super::*;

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
                storage: Default::default(),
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
