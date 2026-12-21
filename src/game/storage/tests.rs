//! Tests for storage services.

use std::collections::HashMap;

use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow};
use crate::game::good::{Good, GoodTag, StorageRule};

use super::*;

const TIME: usize = 0;
const GRAIN: usize = 2;
const CHARCOAL: usize = 3;
const GOLD: usize = 4;
const WATER: usize = 5;
const BRICK: usize = 6;
const BAYS: usize = 7;
const COLD: usize = 8;

fn good(id: usize, decay_rate: f64, classes: &[&str]) -> Good {
    Good {
        id,
        name: format!("g{id}"),
        class: None,
        decay_rate,
        wear_rate: 0.0,
        decay_result: HashMap::new(),
        mass: 1.0,
        volume: 0.0,
        tags: Default::default(),
        categories: vec![],
        storage: crate::game::good::GoodStorage { classes: classes.iter().map(|c| c.to_string()).collect(), service: None },
    }
}

fn service(id: usize, protects: &[&str], capacity: f64, multiplier: f64) -> Good {
    let mut g = good(id, 1.0, &[]);
    g.tags.insert(GoodTag::Restricted);
    g.storage.service = Some(StorageRule {
        protects: protects.iter().map(|c| c.to_string()).collect(),
        capacity,
        decay_multiplier: multiplier,
    });
    g
}

fn world() -> Factuals {
    let mut f = Factuals::new();
    f.goods.insert(TIME, good(TIME, 1.0, &[]));
    f.goods.insert(GRAIN, good(GRAIN, 0.05, &["dry_goods"]));
    f.goods.insert(CHARCOAL, good(CHARCOAL, 0.02, &["dry_goods"]));
    f.goods.insert(GOLD, good(GOLD, 0.001, &["dry_goods"]));
    f.goods.insert(WATER, good(WATER, 0.03, &["liquids"]));
    f.goods.insert(BRICK, good(BRICK, 0.10, &[]));
    f.goods.insert(BAYS, service(BAYS, &["dry_goods"], 100.0, 0.2));
    f
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
}

fn flat(_: usize) -> f64 {
    1.0
}

const PAIL: usize = 9;

/// A durable storage good: a pail for liquids, 50 units a night, decay cut
/// to 30%, 1% rot a night and 15% wear a day of work.
fn pail() -> Good {
    let mut g = service(PAIL, &["liquids"], 50.0, 0.3);
    g.decay_rate = 0.01;
    g.wear_rate = 0.15;
    g.tags.clear();
    g
}

fn holder(rows: &[(usize, f64)]) -> Firm {
    let mut firm = Firm::new(1, "holder".into());
    for &(good, units) in rows {
        firm.property.insert(good, FirmPRow::new().with_quantity(units));
    }
    firm
}

#[test]
fn cover_the_first_night_from_service_units_just_bought_or_made() {
    let f = world();
    // Bought: held quantity, not fresh. One bay covers the 100 grain.
    let mut firm = holder(&[(GRAIN, 100.0), (BAYS, 1.0)]);
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(GRAIN), 100.0 - 100.0 * 0.05 * 0.2);
    near(firm.holding(BAYS), 0.0);
    near(firm.storage_log.service_used, 1.0);
    // Made today: fresh, so it gives cover tonight and does not itself rot tonight.
    let mut firm = holder(&[(GRAIN, 100.0)]);
    let mut row = FirmPRow::new().with_quantity(1.0);
    row.fresh = 1.0;
    firm.property.insert(BAYS, row);
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(GRAIN), 100.0 - 100.0 * 0.05 * 0.2);
    near(firm.holding(BAYS), 1.0);
    // Next night the unsold bay is old, and gone.
    firm.reset_day();
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(BAYS), 0.0);
}

#[test]
fn keep_a_durable_container_on_the_shelf_at_its_own_decay_rate() {
    let mut f = world();
    f.goods.insert(PAIL, pail());
    // 20 pails bought today cover 1000 water on night one and survive it at 1% rot.
    let mut firm = holder(&[(WATER, 1_000.0), (PAIL, 20.0)]);
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(WATER), 1_000.0 - 1_000.0 * 0.03 * 0.3);
    near(firm.holding(PAIL), 20.0 * 0.99);
    near(firm.storage_log.covered_units, 1_000.0);
    near(firm.storage_log.service_used, 20.0);
    near(firm.storage_log.saved_units, 1_000.0 * 0.03 * 0.7);
    // Night two: 19.8 pails cover 990 of the 973 water left.
    firm.reset_day();
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(PAIL), 20.0 * 0.99 * 0.99);
    // With no water to cover the pails still rot only at their own rate.
    let mut idle = holder(&[(PAIL, 10.0)]);
    idle.decay_goods_priced(&f, &flat);
    near(idle.holding(PAIL), 9.9);
    near(idle.storage_log.service_used, 0.0);
}

#[test]
fn wear_a_used_container_at_its_wear_rate_and_still_let_it_cover() {
    let mut f = world();
    f.goods.insert(PAIL, pail());
    // 2 of 20 pails worked today: they wear 15%, the 18 idle ones rot 1%.
    let mut firm = holder(&[(WATER, 500.0), (PAIL, 18.0)]);
    firm.property.get_mut(&PAIL).expect("pails").used = 2.0;
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(PAIL), 19.7 - 18.0 * 0.01);
    near(firm.property[&PAIL].lost, 2.0 * 0.15 + 18.0 * 0.01);
    // The 19.7 pails held cover all 500 water.
    near(firm.holding(WATER), 500.0 - 500.0 * 0.03 * 0.3);
}

#[test]
fn never_cover_a_storage_good_with_another() {
    let mut f = world();
    f.goods.insert(PAIL, pail());
    // The bays protect dry goods, and a pail is in no class.
    let plan = plan_cover(&[(PAIL, 10.0)], &[(BAYS, 5.0)], &f, &flat);
    assert!(plan.is_empty());
    let mut firm = holder(&[(PAIL, 10.0), (BAYS, 5.0)]);
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(PAIL), 9.9);
}

#[test]
fn cut_the_decay_of_fully_covered_stock() {
    let f = world();
    let plan = plan_cover(&[(GRAIN, 100.0)], &[(BAYS, 1.0)], &f, &flat);
    near(plan.covered_units(GRAIN), 100.0);
    near(plan.used[&BAYS], 1.0);
    // 5% of 100 is 5, cut to a fifth.
    near(plan.rot(GRAIN, 100.0, 0.05), 1.0);
    near(plan.saved(GRAIN, 100.0, 0.05), 4.0);
}

#[test]
fn cover_a_lot_in_proportion_when_there_is_cover_for_part_of_it() {
    let f = world();
    // Cover for 60 of the 100 units: 60 rot at the reduced rate, 40 at the full rate.
    let plan = plan_cover(&[(GRAIN, 100.0)], &[(BAYS, 0.6)], &f, &flat);
    near(plan.covered_units(GRAIN), 60.0);
    near(plan.used[&BAYS], 0.6);
    near(plan.rot(GRAIN, 100.0, 0.05), 60.0 * 0.05 * 0.2 + 40.0 * 0.05);
}

#[test]
fn cover_nothing_with_no_service() {
    let f = world();
    let plan = plan_cover(&[(GRAIN, 100.0)], &[], &f, &flat);
    assert!(plan.is_empty());
    near(plan.rot(GRAIN, 100.0, 0.05), 5.0);
    let plan = plan_cover(&[(GRAIN, 100.0)], &[(BAYS, 0.0)], &f, &flat);
    assert!(plan.is_empty());
}

#[test]
fn leave_goods_outside_the_protected_classes_alone() {
    let f = world();
    let stock = [(WATER, 100.0), (BRICK, 100.0), (GRAIN, 100.0)];
    let plan = plan_cover(&stock, &[(BAYS, 10.0)], &f, &flat);
    near(plan.covered_units(WATER), 0.0);
    near(plan.covered_units(BRICK), 0.0);
    near(plan.rot(BRICK, 100.0, 0.10), 10.0);
    // Only the grain is covered, so only one bay is used of the ten.
    near(plan.covered_units(GRAIN), 100.0);
    near(plan.used[&BAYS], 1.0);
}

#[test]
fn never_cover_stock_that_does_not_rot_or_the_service_itself() {
    let mut f = world();
    f.goods.insert(7 + 10, good(17, 0.0, &["dry_goods"]));
    let plan = plan_cover(&[(17, 50.0), (BAYS, 50.0)], &[(BAYS, 5.0)], &f, &flat);
    assert!(plan.is_empty());
}

#[test]
fn spend_scarce_cover_on_the_most_value_at_risk_first() {
    let f = world();
    // Equal prices: grain rots fastest, so it goes first.
    let plan = plan_cover(&[(CHARCOAL, 100.0), (GRAIN, 100.0)], &[(BAYS, 1.0)], &f, &flat);
    near(plan.covered_units(GRAIN), 100.0);
    near(plan.covered_units(CHARCOAL), 0.0);
    // Charcoal at 5 coin a unit puts 0.02 * 5 = 0.1 at risk a unit against grain's 0.05.
    let price = |good: usize| if good == CHARCOAL { 5.0 } else { 1.0 };
    let plan = plan_cover(&[(CHARCOAL, 100.0), (GRAIN, 100.0)], &[(BAYS, 1.0)], &f, &price);
    near(plan.covered_units(CHARCOAL), 100.0);
    near(plan.covered_units(GRAIN), 0.0);
    // With 1.5 bays the rest goes to grain.
    let plan = plan_cover(&[(CHARCOAL, 100.0), (GRAIN, 100.0)], &[(BAYS, 1.5)], &f, &price);
    near(plan.covered_units(CHARCOAL), 100.0);
    near(plan.covered_units(GRAIN), 50.0);
    near(plan.used[&BAYS], 1.5);
}

#[test]
fn use_only_the_service_the_stock_needs() {
    let f = world();
    let plan = plan_cover(&[(GRAIN, 100.0)], &[(BAYS, 50.0)], &f, &flat);
    near(plan.used[&BAYS], 1.0);
}

#[test]
fn hand_stock_to_the_better_tier_first() {
    let mut f = world();
    // A second tier for the same class that halves decay instead of cutting it to a fifth.
    f.goods.insert(COLD, service(COLD, &["dry_goods"], 100.0, 0.5));
    let plan = plan_cover(&[(GRAIN, 150.0)], &[(COLD, 5.0), (BAYS, 1.0)], &f, &flat);
    // The best tier (multiplier 0.2) takes 100 units, the other covers the last 50.
    let rows = &plan.covered[&GRAIN];
    assert_eq!(rows.len(), 2);
    near(rows[0].0, 100.0);
    near(rows[0].1, 0.2);
    near(rows[1].0, 50.0);
    near(rows[1].1, 0.5);
    near(plan.used[&BAYS], 1.0);
    near(plan.used[&COLD], 0.5);
    near(plan.rot(GRAIN, 150.0, 0.05), 100.0 * 0.05 * 0.2 + 50.0 * 0.05 * 0.5);
}

#[test]
fn list_the_services_best_first_and_skip_rules_that_do_nothing() {
    let mut f = world();
    f.goods.insert(COLD, service(COLD, &["dry_goods"], 100.0, 0.5));
    f.goods.insert(9, service(9, &["dry_goods"], 0.0, 0.2));
    f.goods.insert(10, service(10, &["dry_goods"], 100.0, 1.0));
    assert_eq!(storage_services(&f), vec![BAYS, COLD]);
}

#[test]
fn price_the_next_unit_of_service_by_the_rot_it_saves() {
    let f = world();
    let price = |good: usize| if good == CHARCOAL { 5.0 } else { 1.0 };
    let tiers = value_curve(&[(GRAIN, 200.0), (CHARCOAL, 100.0), (WATER, 500.0)], BAYS, &f, &price);
    // Water is not protected. Charcoal first: 100 * 0.02 * 5 * 0.8 = 8 a bay, 1 bay.
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].good, CHARCOAL);
    near(tiers[0].units, 1.0);
    near(tiers[0].value, 8.0);
    // Grain: 100 * 0.05 * 1 * 0.8 = 4 a bay, 2 bays.
    assert_eq!(tiers[1].good, GRAIN);
    near(tiers[1].units, 2.0);
    near(tiers[1].value, 4.0);
    assert!(value_curve(&[(GRAIN, 200.0)], GRAIN, &f, &price).is_empty());
}

fn firm_with(stock: &[(usize, f64)]) -> Firm {
    let mut firm = Firm::new(1, "merchant".into());
    for &(good, units) in stock {
        firm.property.insert(good, FirmPRow::new().with_quantity(units));
    }
    firm
}

#[test]
fn rot_a_firm_s_covered_stock_at_the_reduced_rate_and_use_up_the_service() {
    let f = world();
    let mut firm = firm_with(&[(GRAIN, 100.0), (BAYS, 1.0)]);
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(GRAIN), 99.0);
    near(firm.property[&GRAIN].lost, 1.0);
    // The service itself decays at its own rate: all of it.
    near(firm.holding(BAYS), 0.0);
    near(firm.storage_log.service_used, 1.0);
    near(firm.storage_log.covered_units, 100.0);
    near(firm.storage_log.saved_units, 4.0);
    near(firm.storage_log.saved_value, 4.0);
}

#[test]
fn rot_a_firm_s_stock_in_full_with_no_service() {
    let f = world();
    let mut firm = firm_with(&[(GRAIN, 100.0), (WATER, 100.0), (BRICK, 100.0)]);
    firm.decay_goods(&f);
    near(firm.holding(GRAIN), 95.0);
    near(firm.holding(WATER), 97.0);
    near(firm.holding(BRICK), 90.0);
    assert_eq!(firm.storage_log, NightLog::default());
}

#[test]
fn leave_untagged_goods_to_rot_in_full_beside_plenty_of_cover() {
    let f = world();
    let mut firm = firm_with(&[(GRAIN, 100.0), (WATER, 100.0), (BRICK, 100.0), (BAYS, 10.0)]);
    firm.decay_goods_priced(&f, &flat);
    near(firm.holding(GRAIN), 99.0);
    near(firm.holding(WATER), 97.0);
    near(firm.holding(BRICK), 90.0);
    near(firm.storage_log.service_used, 1.0);
}

#[test]
fn cover_only_the_aging_pile_and_not_what_was_made_today() {
    let f = world();
    let mut firm = firm_with(&[(GRAIN, 100.0), (BAYS, 5.0)]);
    firm.property.get_mut(&GRAIN).expect("row").fresh = 40.0;
    firm.decay_goods_priced(&f, &flat);
    // 60 aging units covered: 60 * 0.05 * 0.2 rot. The 40 fresh units do not rot.
    near(firm.holding(GRAIN), 100.0 - 60.0 * 0.05 * 0.2);
    near(firm.storage_log.covered_units, 60.0);
    near(firm.storage_log.service_used, 0.6);
}

#[test]
fn rank_a_firm_s_cover_by_the_price_it_is_given() {
    let f = world();
    let mut firm = firm_with(&[(GRAIN, 100.0), (CHARCOAL, 100.0), (BAYS, 1.0)]);
    firm.decay_goods_priced(&f, &|good| if good == CHARCOAL { 5.0 } else { 1.0 });
    near(firm.holding(CHARCOAL), 100.0 - 100.0 * 0.02 * 0.2);
    near(firm.holding(GRAIN), 100.0 - 100.0 * 0.05);
}

#[test]
fn load_the_shipped_world_with_warehousing_and_its_classes() {
    let factuals = Factuals::load_from_path(std::path::Path::new("data/world")).expect("world data");
    let bays = factuals.goods.values().find(|g| g.name == "warehousing").expect("warehousing good");
    let rule = bays.storage_rule().expect("a storage rule");
    assert_eq!(rule.protects, vec!["dry_goods".to_string()]);
    near(rule.capacity, 100.0);
    near(rule.decay_multiplier, 0.2);
    near(bays.decay_rate, 1.0);
    let grain = factuals.goods.values().find(|g| g.name == "grain").expect("grain");
    assert!(grain.is_stored_in(&rule.protects));
    let water = factuals.goods.values().find(|g| g.name == "water").expect("water");
    assert!(!water.is_stored_in(&rule.protects));
    // Best cover first: pots, warehousing, buckets.
    assert_eq!(storage_services(&factuals), vec![27, bays.id, 10]);
    // The durable containers: passive capital, kept on a shelf, not themselves stored.
    let bucket = factuals.goods.get(&10).expect("buckets");
    let pot = factuals.goods.get(&27).expect("pots");
    assert_eq!((bucket.name.as_str(), pot.name.as_str()), ("buckets", "pots"));
    assert!(bucket.storage.classes.is_empty() && pot.storage.classes.is_empty());
    near(bucket.decay_rate, 0.01);
    near(pot.decay_rate, 0.008);
    // The wear a day of work puts on them is what the old decay rate was.
    near(bucket.working_decay(), 0.15);
    near(pot.working_decay(), 0.07);
    let (b, p) = (bucket.storage_rule().expect("bucket rule"), pot.storage_rule().expect("pot rule"));
    assert_eq!(b.protects, vec!["liquids".to_string()]);
    assert_eq!(p.protects, vec!["liquids".to_string(), "foods".to_string()]);
    let bread = factuals.goods.values().find(|g| g.name == "bread").expect("bread");
    assert!(grain.is_stored_in(&p.protects) && bread.is_stored_in(&p.protects));
    assert!(water.is_stored_in(&b.protects) && !bread.is_stored_in(&b.protects));
    // The process that makes it is open to the founder.
    let process = factuals.processes.values().find(|p| p.name == "warehouse").expect("warehouse process");
    assert!(process.outputs.iter().any(|o| o.good == bays.id));
}
