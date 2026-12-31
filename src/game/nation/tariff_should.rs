//! Tests for the nation.

use crate::game::util::HashMap;

use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::good::Good;
use crate::game::module::{GoodTarget, Module, Price, TaxKind};
use crate::game::trade::ExternalMarketData;

use super::helpers::*;
use super::*;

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
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags: Default::default(),
            categories: vec![],
            storage: Default::default(),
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
    let keys: crate::game::util::HashSet<String> = [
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
