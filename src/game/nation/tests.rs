//! Tests for the nation.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::module::{AppliesTo, Price, TaxKind};
use crate::game::personality::Personality;
use crate::game::pop::SellOffer;
use crate::game::module::{GoodTarget, Module, PublicPricing};

use super::*;

/// Synthetic goods for military tests. The ids are local to the tests;
/// the military finds them by tag, not by id.
const TEST_WEAPON: usize = 17;
const TEST_ARMOR: usize = 116;
const TEST_SUPPLIES: usize = 117;

fn military_factuals() -> Factuals {
    let mut f = Factuals::new();
    let tagged = |id: usize, name: &str, tag: GoodTag| Good {
        id,
        name: name.into(),
        class: None,
        decay_rate: 0.0,
        wear_rate: 0.0,
        decay_result: Default::default(),
        mass: 0.0,
        volume: 0.0,
        tags: [tag].into_iter().collect(),
        categories: Default::default(),
        storage: Default::default(),
    };
    f.goods.insert(TEST_WEAPON, tagged(TEST_WEAPON, "test_weapon", GoodTag::Weapon));
    f.goods.insert(TEST_ARMOR, tagged(TEST_ARMOR, "test_armor", GoodTag::Armor));
    f.goods.insert(TEST_SUPPLIES, tagged(TEST_SUPPLIES, "test_supplies", GoodTag::MilitarySupply));
    f
}

use crate::game::good::{Good, GoodTag};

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

    nation.fill_actor_taxes(&mut actors, &market, &factuals, 1.0);
    // Only good 1: 10 * 2.0 * 0.1 = 2.0. Good 2 is ignored.
    let tax = actors.pops[&10].pending_tax;
    assert!((tax - 2.0).abs() < 1e-9, "expected 2.0, got {tax}");
}

#[test]
fn legitimacy_target_from_mood() {
    use crate::game::actors::Actors;
    let mut actors = Actors::new();
    let pop = crate::game::pop::Pop::new(1);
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
    use crate::game::util::HashMap;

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
    let mut sales = HashMap::default();

    nation.early_market_day(&market, &factuals, &mut offers, &mut pops, &mut [], &mut sales);
    assert!((nation.holding(1) - 4.0).abs() < 1e-9, "nation should have bought 4 units");
    assert!((pops[0].holding(1) - 1.0).abs() < 1e-9, "seller stock should be deducted");
    assert!(offers.iter().any(|o| matches!(o.seller, crate::game::actor::Actor::Nation(1))));

    // Buy-and-resell (owned_firm: None) must NOT spawn a firm.
    let mut factuals = Factuals::new();
    let mut proc = crate::game::process::Process::new(42, "make grain", 0);
    proc.outputs.push(crate::game::process::ProcessOutput::new(1, 1.0, false));
    factuals.processes.insert(42, proc);
    let mut firms_map = HashMap::default();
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
    let factuals = military_factuals();
    use crate::game::firm::FirmPRow;
    use crate::game::pop::SellOffer;
    use crate::game::pop_property::PopPRow;

    let coin = 0usize;
    let grain = 1usize;
    let bureaucracy = crate::game::good::BUREAUCRACY;
    let blades = TEST_WEAPON;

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
    let mut sales = HashMap::default();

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
    nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, None);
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
    let mut sales = HashMap::default();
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
        (TEST_ARMOR, "armor", 0.01),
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
                decay_result: HashMap::default(),
                mass: 1.0,
                volume: 0.0,
                tags: Default::default(),
                categories: vec![],
                storage: Default::default(),
            },
        );
    }
    let mut nation = Nation::new(1, "Test");
    nation.receive(111, 10.0);
    nation.receive(TEST_ARMOR, 100.0);
    nation.receive(1, 50.0);

    let decayed = nation.decay_goods(&factuals);
    assert_eq!(nation.holding(111), 0.0, "bureaucracy with decay 1.0 must vanish");
    assert!((decayed[&111] - 10.0).abs() < 1e-9);
    assert!((nation.holding(TEST_ARMOR) - 99.0).abs() < 1e-9, "armor with decay 0.01 loses 1%");
    assert!((decayed[&TEST_ARMOR] - 1.0).abs() < 1e-9);
    assert!((nation.holding(1) - 50.0).abs() < 1e-9, "non-decaying good stays intact");
    assert!(!decayed.contains_key(&1));
}

#[test]
fn authority_target_depends_on_enforcement_held() {
    let mut nation = Nation::new(1, "Test");
    nation.legitimacy = 1.0; // enforcement_need for 100 households = 1.0

    assert!((nation.authority_target(100.0) - 0.0).abs() < 1e-9, "no enforcement => 0.0");
    nation.receive(crate::game::good::ENFORCEMENT, 0.5);
    assert!((nation.authority_target(100.0) - 0.5).abs() < 1e-9, "half enforcement => 0.5");
    nation.receive(crate::game::good::ENFORCEMENT, 1.5); // total 2.0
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

    // WealthTax must tax all 30 coin (property + savings) => 3.0, and BabyTax
    // taxes 0.5 * 4.0 * 2.0 = 4.0 in the same walk.
    nation.fill_actor_taxes(&mut actors, &market, &factuals, 1.0);
    assert!((actors.pops[&10].pending_tax - 7.0).abs() < 1e-9, "wealth tax must include savings");
    // BabyTax clears live_births so it cannot double-tax.
    assert_eq!(actors.pops[&10].demographics.household.live_births, 0.0);

    // Second call must add only the wealth tax again, nothing from the baby tax.
    actors.pops.get_mut(&10).unwrap().pending_tax = 0.0;
    nation.fill_actor_taxes(&mut actors, &market, &factuals, 1.0);
    assert!((actors.pops[&10].pending_tax - 3.0).abs() < 1e-9);
}

#[test]
fn actor_taxes_share_one_walk_and_attribute_revenue_per_module() {
    use crate::game::actors::Actors;
    use crate::game::firm::FirmPRow;
    use crate::game::household::HouseholdTarget;
    use crate::game::pop_property::PopPRow;

    let coin = 1usize;
    let mut nation = Nation::new(1, "Test");
    nation.legitimacy = 1.0; // compliance 1.0: everything assessed is demanded
    nation.modules.push(Module::PollTax {
        target: HouseholdTarget::HOUSEHOLD,
        rate: Price::Static(1.0),
        applies_to: AppliesTo::Pops,
    });
    nation.modules.push(Module::WealthTax {
        target: GoodTarget::default(),
        rate: Price::Static(0.1),
        floor: 0.0,
        applies_to: AppliesTo::Both,
    });
    nation.modules.push(Module::IncomeTax { rate: Price::Static(0.5) });
    nation.modules.push(Module::BabyTax { rate: Price::Static(2.0) });

    // Rich pop: 4 households, 0.5 live births, 100 coin, 10 wages.
    // poll 4.0, baby 0.5 * 4 * 2 = 4.0, wealth 10.0, income 5.0.
    let mut rich = crate::game::pop::Pop::new(10);
    rich.demographics.household.count = 4.0;
    rich.demographics.household.live_births = 0.5;
    rich.property.insert(coin, PopPRow::new(100.0));
    rich.records.owner_pay = 10.0;

    // Cash-constrained pop: 2 households, 3 coin, 4 wages.
    // poll 2.0, wealth 0.3, income 2.0 = 4.3 assessed but only 3 coin to pay.
    let mut poor = crate::game::pop::Pop::new(11);
    poor.demographics.household.count = 2.0;
    poor.property.insert(coin, PopPRow::new(3.0));
    poor.records.owner_pay = 4.0;

    // Firm: only the wealth tax reaches it: 50 coin * 0.1 = 5.0.
    let mut firm = crate::game::firm::Firm::new(20, "Shop".to_string());
    firm.property.insert(coin, FirmPRow { quantity: 50.0, ..Default::default() });

    let mut actors = Actors::new();
    actors.pops.insert(10, rich);
    actors.pops.insert(11, poor);
    actors.firms.insert(20, firm);

    let mut market = crate::game::market::Market::new(1);
    market.currencies.push(coin);
    market.set_amv(coin, 1.0);
    let factuals = crate::game::factuals::Factuals::new();

    nation.fill_actor_taxes(&mut actors, &market, &factuals, 1.0);
    assert!((actors.pops[&10].pending_tax - 23.0).abs() < 1e-9);
    assert!((actors.pops[&11].pending_tax - 4.3).abs() < 1e-9);
    assert!((actors.firms[&20].pending_tax - 5.0).abs() < 1e-9);
    assert_eq!(actors.pops[&10].demographics.household.live_births, 0.0);

    // Collection settles each actor once. The rich pop and the firm pay in
    // full; the poor pop pays its 3 coin, split across modules by what each
    // assessed (2.0 poll, 0.3 wealth, 2.0 income out of 4.3).
    let collected = nation.collect_taxes(coin, &mut actors);
    assert!((collected - 31.0).abs() < 1e-9, "collected {collected}");
    assert!((nation.holding(coin) - 31.0).abs() < 1e-9);
    assert_eq!(actors.pops[&11].property[&coin].quantity, 0.0);
    let revenue: Vec<f64> = nation.module_stats.iter().map(|s| s.today_revenue).collect();
    let expected = [
        4.0 + 3.0 * 2.0 / 4.3,         // poll
        10.0 + 3.0 * 0.3 / 4.3 + 5.0,  // wealth: rich pop, poor pop, firm
        5.0 + 3.0 * 2.0 / 4.3,         // income
        4.0,                           // baby
    ];
    for (got, want) in revenue.iter().zip(expected) {
        assert!((got - want).abs() < 1e-9, "module revenue {got} != {want}");
    }
    let total: f64 = revenue.iter().sum();
    assert!((total - collected).abs() < 1e-9, "per-module revenue must add up to the total");
    assert_eq!(actors.pops[&10].pending_tax, 0.0);
    assert_eq!(actors.pops[&11].pending_tax, 0.0);
    assert_eq!(actors.firms[&20].pending_tax, 0.0);
}

#[test]
fn fill_vat_applies_every_vat_module_in_one_firm_walk() {
    use crate::game::actors::Actors;

    let mut nation = Nation::new(1, "Test");
    nation.modules.push(Module::Vat { rate: Price::Static(0.1) });
    nation.modules.push(Module::Vat { rate: Price::Static(0.2) });
    let mut firm = crate::game::firm::Firm::new(20, "Shop".to_string());
    firm.budget.output_value = 100.0;
    firm.budget.input_cost = 60.0;
    let mut actors = Actors::new();
    actors.firms.insert(20, firm);

    nation.fill_vat(&mut actors, 1.0);
    // Value added 40: 40 * 0.1 + 40 * 0.2 = 12.
    assert!((actors.firms[&20].pending_tax - 12.0).abs() < 1e-9);
    // An ineffective module is skipped.
    actors.firms.get_mut(&20).unwrap().pending_tax = 0.0;
    nation.module_stats[0].effectiveness = 0.0;
    nation.fill_vat(&mut actors, 1.0);
    assert!((actors.firms[&20].pending_tax - 8.0).abs() < 1e-9);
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
    let armor_good = world.goods.values().find(|g| g.name == "armor").expect("armor good");
    let supplies_good = world.goods.values().find(|g| g.name == "military_supplies").expect("military_supplies good");

    let factuals = world_with_firm_tester();
    let armor = factuals.processes.values().find(|p| p.name == "make armor").expect("make armor process");
    assert!(armor.outputs.iter().any(|o| o.good == armor_good.id));
    assert!(armor.is_valid());

    let supplies = factuals.processes.values().find(|p| p.name == "make military_supplies").expect("make military_supplies process");
    assert!(supplies.outputs.iter().any(|o| o.good == supplies_good.id));
    assert!(supplies.is_valid());
}

#[test]
fn armor_and_military_supplies_are_industrial_and_valid() {
    let factuals = world_with_firm_tester();

    // New firms and new firm lines only take industrial processes, see
    // `found_firm` and the firm line candidates in `playstate::found`.
    // A firm has no time of its own, so each hires a labor good.
    let id_of = |name: &str| factuals.goods.values().find(|g| g.name == name).unwrap_or_else(|| panic!("good {name}")).id;
    let proc_of = |name: &str| factuals.processes.values().find(|p| p.name == name).unwrap_or_else(|| panic!("process {name}")).id;
    for (pname, oname, lname) in [("make armor", "armor", "smith_labor"), ("make military_supplies", "military_supplies", "kitchen_labor")] {
        let id = proc_of(pname);
        let output = id_of(oname);
        let labor = id_of(lname);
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
    let market = crate::game::market::Market::new(1);
    let factuals = crate::game::factuals::Factuals::new();
    nation.fill_actor_taxes(&mut actors, &market, &factuals, 1.0);
    assert!((actors.pops[&10].pending_tax - 4.0).abs() < 1e-9, "HOUSEHOLD target must count h.count (4), not people (20)");

    // Compare against ANY which counts all 20 people.
    actors.pops.get_mut(&10).unwrap().pending_tax = 0.0;
    nation.modules.clear();
    nation.modules.push(Module::PollTax {
        target: HouseholdTarget::ANY,
        rate: Price::Static(1.0),
        applies_to: AppliesTo::Pops,
    });
    nation.fill_actor_taxes(&mut actors, &market, &factuals, 1.0);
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
    let mut sales = HashMap::default();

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
        cooperation: 0.0,
    };
    let senate = Personality {
        aggression: -1.0,
        novelty: 0.5,
        centralization: -0.5,
        intervention: -0.4,
        cooperation: 0.0,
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
    let factuals = military_factuals();
    let mut nation = Nation::new(1, "Test");
    nation.military.size = 10.0;
    nation.military.enforcement_share = 0.0;
    // No blades, no armor held: every man still counts 1 force and 1 armor.
    assert_eq!(nation.military.stabilized_ratings(0.0, 0.0), (10.0, 10.0));
    for _ in 0..120 {
        nation.update_military_ratings(&factuals);
    }
    assert!((nation.military.force - 10.0).abs() < 0.01, "baseline force = size, got {}", nation.military.force);
    assert!((nation.military.armor - 10.0).abs() < 0.01, "baseline armor = size, got {}", nation.military.armor);
    // Supplies do not change the rating for now.
    nation.receive(TEST_SUPPLIES, 100.0);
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
    let factuals = military_factuals();
    let mut nation = Nation::new(1, "Test");
    nation.military.size = 10.0;
    nation.military.enforcement_share = 0.0;
    nation.receive(TEST_WEAPON, 10.0);
    nation.receive(TEST_ARMOR, 10.0);
    // Rises smoothly from 0 toward 20 (10 men, each armed and armored) without overshooting.
    let mut last = 0.0;
    for _ in 0..120 {
        nation.update_military_ratings(&factuals);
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
    fresh.receive(TEST_WEAPON, 10.0);
    fresh.update_military_ratings(&factuals);
    assert!((fresh.military.force - MILITARY_RATING_RATE * 20.0).abs() < 1e-9);
    // Lose the gear: force and armor roll back down to the manpower baseline, not to 0.
    nation.pay_out(TEST_WEAPON, 10.0);
    nation.pay_out(TEST_ARMOR, 10.0);
    let mut prev = nation.military.force;
    for _ in 0..200 {
        nation.update_military_ratings(&factuals);
        assert!(nation.military.force <= prev + 1e-12, "force only falls once gear is gone");
        assert!(nation.military.force >= 10.0 - 1e-9, "never below the baseline of one per man");
        prev = nation.military.force;
    }
    assert!((nation.military.force - 10.0).abs() < 0.01, "back to baseline: {}", nation.military.force);
    assert!((nation.military.armor - 10.0).abs() < 0.01);
    // Losing men lowers the target too.
    nation.military.size = 4.0;
    for _ in 0..200 {
        nation.update_military_ratings(&factuals);
    }
    assert!((nation.military.force - 4.0).abs() < 0.01);
}

#[test]
fn repeated_military_purchases_do_not_ratchet_force() {
    use crate::game::firm::FirmPRow;
    let factuals = military_factuals();
    let coin = 0usize;
    let blades = TEST_WEAPON;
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
    let mut sales = HashMap::default();
    for _ in 0..10 {
        let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: blades, amount: 50.0 }];
        nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, None);
    }
    assert!((nation.holding(blades) - 3.0).abs() < 1e-9, "only one blade per man is held");
    assert_eq!(nation.military.force, 0.0, "buying gear does not add force by itself; it only raises the rolling target");
    for _ in 0..100 {
        nation.update_military_ratings(&factuals);
        let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: blades, amount: 50.0 }];
        nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, None);
    }
    // 3 men all armed: 3 * 2.0, however many buys happened.
    assert!((nation.military.force - 6.0).abs() < 0.01, "force is stable, not ratcheting: {}", nation.military.force);
}

#[test]
fn empty_army_has_no_force_offence_or_defence() {
    let factuals = military_factuals();
    let mut nation = Nation::new(1, "Test");
    nation.military.size = 5.0;
    nation.military.enforcement_share = 0.0;
    nation.receive(TEST_WEAPON, 5.0);
    nation.receive(TEST_ARMOR, 5.0);
    for _ in 0..50 {
        nation.update_military_ratings(&factuals);
    }
    assert!(nation.military.force > 5.0 && nation.military.armor > 5.0);
    assert!(nation.military.offensive_power() > 0.0 && nation.military.defensive_power() > 0.0);
    // The men leave; the gear stays in the treasury. Everything zeroes at once.
    nation.military.size = 0.0;
    nation.update_military_ratings(&factuals);
    assert_eq!(nation.military.force, 0.0);
    assert_eq!(nation.military.armor, 0.0);
    assert_eq!(nation.military.offensive_power(), 0.0);
    assert_eq!(nation.military.defensive_power(), 0.0);
    // Even a stale rating cannot make power with no men.
    nation.military.force = 99.0;
    nation.military.armor = 99.0;
    assert_eq!(nation.military.offensive_power(), 0.0);
    assert_eq!(nation.military.defensive_power(), 0.0);
    nation.update_military_ratings(&factuals);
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
    market.market_day(factuals, &mut pops, &mut firms, rng, &crate::game::util::HashSet::default(), Some(nation));
    market.move_prices(factuals);
}

fn dealing_factuals() -> Factuals {
    let mut factuals = military_factuals();
    factuals.config.deal.enabled = true;
    factuals
}

fn armor_market() -> Market {
    let mut market = Market::new(1);
    market.currencies.push(0);
    market.set_amv(TEST_ARMOR, 1.0);
    market.set_amv(TEST_SUPPLIES, 1.0);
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
    for good in [TEST_ARMOR, TEST_SUPPLIES] {
        let row = &market.goods[&good];
        assert!((row.sought - 5.0).abs() < 1e-9, "good {good}: army of 5 seeks 5, got {}", row.sought);
        assert!(row.unmet > 0.0, "good {good}: unmet demand recorded");
        assert!(row.deal.stand_in_bid.is_some(), "good {good}: nation's unmet bid stands in");
        assert!(market.demand_gap(good, 0.0) > 0.0, "good {good}: founders see the gap");
    }
    let start = (market.price(TEST_ARMOR), market.price(TEST_SUPPLIES));
    let mut last = start;
    for _ in 0..20 {
        nation_market_day(&mut market, &factuals, &mut nation, &mut rng);
        let now = (market.price(TEST_ARMOR), market.price(TEST_SUPPLIES));
        assert!(now.0 >= last.0 - 1e-12 && now.1 >= last.1 - 1e-12, "prices do not fall while unmet: {last:?} -> {now:?}");
        last = now;
    }
    assert!(last.0 > start.0 * 1.2, "armor price pulled up: {} -> {}", start.0, last.0);
    assert!(last.1 > start.1 * 1.2, "supplies price pulled up: {} -> {}", start.1, last.1);
    assert!(nation.buy_bids[&TEST_ARMOR] > 1.0, "nation bid stepped up: {}", nation.buy_bids[&TEST_ARMOR]);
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
    let start = (market.price(TEST_ARMOR), market.price(TEST_SUPPLIES));
    for _ in 0..20 {
        nation_market_day(&mut market, &factuals, &mut nation, &mut rng);
    }
    for good in [TEST_ARMOR, TEST_SUPPLIES] {
        let row = &market.goods.get(&good);
        assert!(row.is_none_or(|row| row.sought <= 0.0), "good {good}: no phantom demand");
        assert_eq!(market.demand_gap(good, 0.0), 0.0, "good {good}: no gap");
    }
    assert_eq!((market.price(TEST_ARMOR), market.price(TEST_SUPPLIES)), start, "no pull from unfunded demand");
    assert_eq!(nation.debt, nation.debt_cap());
}

#[test]
fn nation_military_buy_respects_asks_and_logs_bought_units() {
    let factuals = dealing_factuals();
    let mut market = armor_market();
    market.set_amv(TEST_WEAPON, 1.0);
    let mut nation = Nation::new(1, "Kingdom");
    nation.receive(0, 1000.0);
    nation.military.size = 3.0;
    let mut firm = crate::game::firm::Firm::new(20, "Armory".to_string());
    firm.property.insert(TEST_ARMOR, crate::game::firm::FirmPRow { quantity: 10.0, ..Default::default() });
    let mut firms = vec![firm];
    let mut pops: Vec<crate::game::pop::Pop> = Vec::new();
    let coin_before = nation.holding(0) + firms[0].holding(0);

    // Day 1: the seller asks 1.5, above the nation's bid at the market price 1.0.
    let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: TEST_ARMOR, amount: 10.0 }];
    market.deal_asks.insert((Actor::Firm(20), TEST_ARMOR), 1.25);
    let mut sales = HashMap::default();
    let mut book = crate::game::pop::ShopBook::default();
    nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, Some(&mut book));
    assert_eq!(nation.holding(TEST_ARMOR), 0.0, "priced out by an ask above its bid");
    assert!((book.sought[&TEST_ARMOR] - 3.0).abs() < 1e-9);
    assert!((book.deal.priced_out[&TEST_ARMOR].0 - 3.0).abs() < 1e-9, "priced-out units logged");
    assert!(nation.buy_bids[&TEST_ARMOR] > 1.0, "bid steps up after being priced out");

    // Next days: the bid climbs past the ask and the nation buys at the midpoint.
    for _ in 0..10 {
        if nation.holding(TEST_ARMOR) >= 3.0 { break; }
        let mut offers = vec![SellOffer { seller: Actor::Firm(20), good: TEST_ARMOR, amount: 10.0 - nation.holding(TEST_ARMOR) }];
        let mut book = crate::game::pop::ShopBook::default();
        nation.buy_military_goods_booked(&market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, Some(&mut book));
    }
    assert!((nation.holding(TEST_ARMOR) - 3.0).abs() < 1e-9, "bought one per soldier: {}", nation.holding(TEST_ARMOR));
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
    nation.receive(crate::game::good::ENFORCEMENT, 100.0);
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
    market.set_amv(crate::game::good::BUREAUCRACY, 1.0);
    market.set_amv(crate::game::good::ENFORCEMENT, 1.0);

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
    nation.receive(crate::game::good::BUREAUCRACY, 1.0);
    nation.receive(crate::game::good::ENFORCEMENT, 10.0);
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
    market.set_amv(crate::game::good::BUREAUCRACY, 1.0);
    market.set_amv(crate::game::good::ENFORCEMENT, 1.0);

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
    market.set_amv(crate::game::good::BUREAUCRACY, 200.0);
    market.set_amv(crate::game::good::ENFORCEMENT, 200.0);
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
    let tax_only_cap = nation.admin_bid_ceiling(crate::game::good::BUREAUCRACY, 1600.0);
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
    let with_spending_cap = nation.admin_bid_ceiling(crate::game::good::BUREAUCRACY, 1600.0);
    assert!(
        with_spending_cap < tax_only_cap && with_spending_cap >= 0.25,
        "spending law should pull admin cap down ({with_spending_cap} < {tax_only_cap})"
    );

    // 3. Pre-seed runaway bids for bureaucracy (111) and armor (116) and verify
    //    buy_admin_goods_booked & buy_military_goods_booked pull them down to ceiling.
    nation.buy_bids.insert(crate::game::good::BUREAUCRACY, 2500.0);
    nation.buy_bids.insert(116, 3000.0);
    nation.military.size = 5.0;
    let mut offers = Vec::new();
    let mut pops = Vec::new();
    let mut firms = Vec::new();
    let mut sales = HashMap::default();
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
        nation.buy_bids[&crate::game::good::BUREAUCRACY] <= with_spending_cap + 1e-9,
        "bureaucracy bid clamped to ceiling {with_spending_cap}, got {}",
        nation.buy_bids[&crate::game::good::BUREAUCRACY]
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
        nation.buy_bids[&TEST_ARMOR] <= mil_budget.max(10.0) + 1e-9,
        "armor bid clamped to military budget ceiling {}, got {}",
        mil_budget.max(10.0),
        nation.buy_bids[&TEST_ARMOR]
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
                decay_result: HashMap::default(),
                mass: 1.0,
                volume: 0.0,
                tags: Default::default(),
                categories: vec![],
                storage: Default::default(),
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
    assert_eq!(neutral.modules.len(), 2);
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
    // Staple PublicProvision was removed with STAPLE_GOODS. The ruler still
    // enacts the revenue and ban laws below.
    assert!(
        !etatist.modules.iter().any(|m| matches!(m, Module::PublicProvision { .. })),
        "no staple provision is offered, got {:?}",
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
    proc121.outputs.push(crate::game::process::ProcessOutput::new(crate::game::good::BUREAUCRACY, 1.0, false));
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

    let mut firms = HashMap::default();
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

    assert_eq!(firms[&b_id].production_line_count(), 1, "bureaucracy firm must have a ProductionLine");
    assert_eq!(firms[&b_id].production_line_at(0).process, 121);

    // Sync target_runs and production_line[0].target to bureaucracy_needs(1000.0).0 = 20.0.
    nation.sync_bureaucracy_firm_target(&mut firms, &factuals, 1000.0);
    let expected_target = nation.bureaucracy_needs(1000.0).0;
    assert!((firms[&b_id].strategy.lines[0].target_runs - expected_target).abs() < 1e-9);
    assert!(
        (firms[&b_id].production_line_at(0).target.unwrap_or(0.0) - expected_target).abs() < 1e-9,
        "ProductionLine target must sync with bureaucracy_needs"
    );

    // Clearing production_line and re-syncing must restore it.
    firms.get_mut(&b_id).unwrap().set_production_lines(vec![]);
    nation.sync_bureaucracy_firm_target(&mut firms, &factuals, 1000.0);
    assert_eq!(firms[&b_id].production_line_count(), 1);
    assert_eq!(firms[&b_id].production_line_at(0).process, 121);
    assert!((firms[&b_id].production_line_at(0).target.unwrap_or(0.0) - expected_target).abs() < 1e-9);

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
    let full_eff_cap = nation.admin_bid_ceiling(crate::game::good::BUREAUCRACY, 1600.0);
    nation.module_stats[0].effectiveness = 0.25;
    let low_eff_cap = nation.admin_bid_ceiling(crate::game::good::BUREAUCRACY, 1600.0);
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

    let mut pops = HashMap::default();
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
    let mut sales = HashMap::default();
    let minted = nation.early_market_day_booked(
        &market, &factuals, &mut offers, &mut pops, &mut firms, &mut sales, None,
    );
    assert_eq!(minted.total(), 0.0);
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
    let mut sales2 = HashMap::default();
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
    let mut sales3 = HashMap::default();
    let debt_before = nation3.debt;
    let minted3 = nation3.early_market_day_booked(
        &market, &factuals, &mut offers3, &mut pops, &mut firms3, &mut sales3, None,
    );
    assert_eq!(minted3.total(), 0.0, "must not mint debt for PublicProvision during budgetary crisis");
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
    assert_eq!(nation.holding(crate::game::good::BUREAUCRACY), 0.0);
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
    let bureaucracy = crate::game::good::BUREAUCRACY;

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
    let mut sales = HashMap::default();
    let mut offers = mk_offers();
    let debt_before = crisis.debt;
    let minted = crisis.buy_admin_goods_booked(
        &market, &factuals, &mut offers, &mut pops, &mut firms, 1000.0, &mut sales, None,
    );
    assert_eq!(minted.total(), 0.0, "no debt minted for admin goods in budgetary crisis");
    assert!((crisis.debt - debt_before).abs() < 1e-9);

    // Control: outside crisis the same empty treasury does borrow.
    let mut calm = Nation::new(2, "CalmAdmin");
    calm.revenue_ema = 40.0;
    let mut pops = vec![seller.clone()];
    let mut offers = mk_offers();
    let minted = calm.buy_admin_goods_booked(
        &market, &factuals, &mut offers, &mut pops, &mut firms, 1000.0, &mut sales, None,
    );
    assert!(minted.total() > 0.0, "outside crisis admin buys may still borrow");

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
    assert_eq!(minted.total(), 0.0);
    assert!(crisis_cash.holding(bureaucracy) > 0.0, "crisis still buys admin goods with cash on hand");

    // (b) cover_firm_losses: internal bureaucracy firm + state-owned PublicProvision firm.
    let mut market2 = Market::new(1);
    market2.currencies.push(coin);
    let mut factuals2 = Factuals::new();
    let mut proc121 = crate::game::process::Process::new(121, "make bureaucracy", 0);
    proc121.outputs.push(crate::game::process::ProcessOutput::new(crate::game::good::BUREAUCRACY, 1.0, false));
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
    let mut firms_map = HashMap::default();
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
    let mut soldiers = HashMap::default();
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

    let mut pops: HashMap<usize, crate::game::pop::Pop> = HashMap::default();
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

#[test]
fn provision_resale_counts_as_listed_when_the_nation_also_keeps_the_same_good() {
    use rand::SeedableRng;
    // Blades (17) are both a public provision (bought and re-listed by the
    // nation) and a military good (bought and kept). The re-listed provision
    // units are sold twice, once to the nation and once by it, so they must
    // count as listed later even though the nation kept other blades.
    let mut factuals = Factuals::new();
    factuals.config.deal.enabled = true;
    for id in [0usize, 17] {
        factuals.goods.insert(id, crate::game::good::Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 0.0,
            tags: Default::default(),
            categories: vec![],
            storage: Default::default(),
        });
    }
    let mut market = Market::new(1);
    market.currencies.push(0);
    market.set_amv(17, 1.0);
    let mut nation = Nation::new(1, "Kingdom");
    nation.receive(0, 100_000.0);
    nation.military.size = 30.0;
    nation.modules.push(Module::PublicProvision {
        good: 17,
        target_units: 10.0,
        pricing: PublicPricing::Competitive,
        allow_debt: true,
        owned_firm: None,
    });
    let mut seller = crate::game::pop::Pop::new(10);
    seller.property.insert(17, crate::game::pop_property::PopPRow::new(40.0));
    let mut buyer = crate::game::pop::Pop::new(11);
    buyer.property.insert(0, crate::game::pop_property::PopPRow::new(1000.0));
    buyer.desires[0].push(crate::game::desire::Desire {
        last_fill: Vec::new(),
        tier: 0,
        source: crate::game::demographic_source::DemographicSource::Species(0),
        demo_desire_id: 1,
        priority: 0,
        target: vec![crate::game::desire::DesireTarget::new(17, crate::game::desire::DesireTargetType::Consume, 1.0)],
        amount: 30.0,
        satisfaction: 0.0,
        category: None,
        effect: vec![],
        scalar: crate::game::scalingfactor::ScalingFactor::Fixed(1.0),
        decay: 1.0,
    });
    let mut pops = vec![seller, buyer];
    let mut firms: Vec<crate::game::firm::Firm> = Vec::new();
    let mut rng = rand::rngs::StdRng::seed_from_u64(7);
    // Panicked at deals.rs salability assert before the early_sales fix.
    market.market_day(&factuals, &mut pops, &mut firms, &mut rng, &crate::game::util::HashSet::default(), Some(&mut nation));
    let row = &market.goods[&17];
    assert!(pops[1].holding(17) > 0.0, "the buyer bought the nation's re-listed blades");
    assert!(row.volume > row.offered, "volume {} counts the re-listed units twice, offered {}", row.volume, row.offered);
    assert!(row.salability.is_finite() && row.salability <= 1.0 + 1e-9, "salability {}", row.salability);
}

#[test]
fn locked_foreign_borrow_prints_then_unlock_switches() {
    use std::collections::BTreeMap;
    use crate::game::tech::Technology;

    // Root is start and does not list foreign borrow. Tech 2 locks it
    // and a 10x share cap.
    let mut tree = crate::game::techtree::TechTree::new();
    let mut root = Technology::new(100, "root", 0.0, &[]);
    root.start = true;
    let mut locked = Technology::new(2, "finance", 50.0, &["governance"]);
    locked.features = vec!["gov:foreign_borrow".into(), "share_cap:*10".into()];
    tree.insert_techs(BTreeMap::from([(100, root), (2, locked)])).unwrap();

    let mut market = Market::new(1);
    let mut firms: HashMap<usize, crate::game::firm::Firm> = HashMap::default();
    let mut nation = Nation::new(1, "test");
    nation.receive(9, 20.0); // thin treasury
    nation.revenue_ema = 200.0; // room to borrow before the cap

    let coin = 9;
    let need = 50.0;
    let mut printed_before = 0.0;
    let mut foreign_before = 0.0;

    // 15 days locked: shortfall must print, foreign stays 0.
    for day in 0..15 {
        let holders = market.feature_holders(Actor::Nation(1), &firms);
        nation.foreign_borrow_open = tree.is_feature_open("gov:foreign_borrow", &holders);
        assert!(!nation.foreign_borrow_open, "day {day} should be locked");
        let out = nation.borrow_shortfall_capped_slice(coin, need, &mut []);
        assert_eq!(out.from_foreign, 0.0, "day {day} borrowed foreign while locked");
        assert!(out.minted > 0.0, "day {day} did not print");
        // Spend most of the new cash so the debt cannot be repaid.
        let spend = (nation.holding(coin) - 2.0).max(0.0);
        nation.pay_out(coin, spend);
        nation.service_debt_with_firms(coin, 1.0, &mut firms);
        printed_before = nation.debt;
        foreign_before = nation.foreign_debt;
    }
    assert!(printed_before > 100.0, "printed debt did not build, got {printed_before}");
    assert_eq!(foreign_before, 0.0);
    let cap_locked = tree.share_cap(&[&market.tech]);
    assert!((cap_locked - 10.0).abs() < 1e-9, "locked share cap {cap_locked}");

    // Unlock on the market. Next days foreign-borrow and the cap jumps.
    market.tech.unlocked.insert(2);
    let mut foreign_after = 0.0;
    for day in 0..10 {
        let holders = market.feature_holders(Actor::Nation(1), &firms);
        nation.foreign_borrow_open = tree.is_feature_open("gov:foreign_borrow", &holders);
        assert!(nation.foreign_borrow_open, "day {day} should be open");
        let out = nation.borrow_shortfall_capped_slice(coin, need, &mut []);
        assert!(out.from_foreign > 0.0 || nation.foreign_debt > 0.0, "day {day} did not foreign-borrow");
        let spend = (nation.holding(coin) - 2.0).max(0.0);
        nation.pay_out(coin, spend);
        nation.service_debt_with_firms(coin, 1.0, &mut firms);
        foreign_after = nation.foreign_debt;
    }
    assert!(foreign_after > 0.0, "foreign debt stayed 0 after unlock");
    let holders = market.feature_holders(Actor::Nation(1), &firms);
    let cap_open = tree.share_cap(&holders);
    assert!((cap_open - 100.0).abs() < 1e-9, "open share cap {cap_open}");

    eprintln!(
        "locked: printed={printed_before:.1} foreign={foreign_before:.1} cap={cap_locked:.0} | open: foreign={foreign_after:.1} cap={cap_open:.0}"
    );
}
