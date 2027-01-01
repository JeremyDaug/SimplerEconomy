//! Tests for daily share trading.

use super::*;
use rand::SeedableRng;
use rand::rngs::StdRng;

use crate::game::auction::{AuctionIntent, default_intents, run_auctions_with};
use crate::game::auction_note::AuctionNote;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::{Good, GoodTag};
use crate::game::market::Market;
use crate::game::pop::Pop;
use crate::game::actor::Actor;

const COIN: usize = 1;

/// # Scenario
///
/// A listed firm, a rich holder with 10 shares and a rich buyer. The
/// holder's shares are valued at 20 and trade at 20. Returns the world,
/// market, pops, firms and share good.
fn scenario() -> (Factuals, Market, Vec<Pop>, Vec<Firm>, usize) {
    let mut f = Factuals::new();
    f.goods.insert(COIN, Good {
        id: COIN, name: "coin".into(), class: None, decay_rate: 0.0, wear_rate: 0.0,
        decay_result: Default::default(), mass: 0.0, volume: 0.0,
        tags: Default::default(), categories: Default::default(), storage: Default::default(),
    });
    let mut market = Market::new(1);
    market.currencies.push(COIN);
    market.set_amv(COIN, 1.0);
    let mut holder = Pop::new(1);
    let mut firm = Firm::new(2, "Listed".into());
    let share = crate::game::share::mint_for_firm(&mut f, &mut firm, &mut holder);
    firm.econ_modules.push(crate::game::econ_module::EconomicModule::new_share_registry(
        crate::game::econ_module::ShareRegistry::default_new(),
    ));
    firm.property.get_mut(&share).unwrap().quantity = 0.0;
    firm.shares_outstanding = 10.0;
    holder.property.get_mut(&share).unwrap().quantity = 10.0;
    holder.property.entry(COIN).or_default().quantity = 10000.0;
    holder.auction_notes.insert(share, AuctionNote { daily: 20.0 / 75.0, ..Default::default() });
    let mut buyer = Pop::new(3);
    buyer.property.entry(COIN).or_default().quantity = 100000.0;
    buyer.auction_notes.insert(share, AuctionNote { daily: 20.0 / 75.0, ..Default::default() });
    market.set_amv(share, 20.0);
    (f, market, vec![holder, buyer], vec![firm], share)
}

/// # Holder Intent
///
/// The default intent of pop 1 for `share`. Returns that intent.
fn holder_intent(f: &Factuals, m: &Market, p: &[Pop], firms: &[Firm], share: usize) -> AuctionIntent {
    default_intents(m, f, p, firms).into_iter()
        .find(|i| i.actor == Actor::Pop(1) && i.good == share)
        .expect("holder intent")
}

/// # Cash Short Holders
///
/// A cash-short holder asks below its valuation by a discount proportional
/// to its shortage, never beyond the configured floor. Other holders do not.
#[test]
fn cash_short_share_holders_ask_below_their_valuation_down_to_a_floor() {
    let (mut f, m, mut p, firms, share) = scenario();
    let rich = holder_intent(&f, &m, &p, &firms, share);
    assert!(rich.bid.is_some());
    assert!(rich.reasonable_ask.unwrap() >= 20.0 - 1e-8);

    // The fallback reserve is half of 20, so 5 coin is half the reserve.
    p[0].property.get_mut(&COIN).unwrap().quantity = 5.0;
    let half = holder_intent(&f, &m, &p, &firms, share);
    assert!(half.bid.is_none());
    assert!((half.reasonable_ask.unwrap() - 18.0).abs() < 1e-8, "{half:?}");

    p[0].property.get_mut(&COIN).unwrap().quantity = 0.0;
    p[0].auction_notes.get_mut(&share).unwrap().ask = 16.0;
    let empty = holder_intent(&f, &m, &p, &firms, share);
    assert!((empty.reasonable_ask.unwrap() - 16.0).abs() < 1e-8, "{empty:?}");

    f.config.market.share_cash_discount_ratio = 0.10;
    let changed = holder_intent(&f, &m, &p, &firms, share);
    assert!((changed.reasonable_ask.unwrap() - 18.0).abs() < 1e-8, "{changed:?}");
}

/// # Firm Cash Shortage
///
/// A firm below its reserve target asks below its valuation for shares.
#[test]
fn cash_short_firm_discounts_its_share_ask() {
    let (f, m, p, mut firms, share) = scenario();
    firms[0].property.get_mut(&share).unwrap().quantity = 10.0;
    firms[0].auction_notes.insert(share, AuctionNote { daily: 20.0 / 75.0, ..Default::default() });
    firms[0].reserve_target = 100.0;
    firms[0].property.entry(COIN).or_default().quantity = 25.0;
    let intents = default_intents(&m, &f, &p, &firms);
    let i = intents.iter().find(|i| i.actor == Actor::Firm(2) && i.good == share).unwrap();
    assert!(i.bid.is_none());
    assert!((i.reasonable_ask.unwrap() - 17.0).abs() < 1e-8, "{i:?}");
}

/// # Take Profit
///
/// A holder stops buying and asks its own valuation when the market price
/// rises above that valuation by more than the configured ratio.
#[test]
fn holders_sell_shares_when_price_runs_above_their_valuation() {
    let (mut f, mut m, mut p, firms, share) = scenario();
    p[0].auction_notes.get_mut(&share).unwrap().ask = 28.0;
    let normal = holder_intent(&f, &m, &p, &firms, share);
    assert!(normal.bid.is_some());
    assert!(normal.reasonable_ask.unwrap() > 21.0);

    m.set_amv(share, 30.0);
    let high = holder_intent(&f, &m, &p, &firms, share);
    assert!(high.bid.is_none());
    assert!((high.reasonable_ask.unwrap() - 20.5).abs() < 1e-8, "{high:?}");

    f.config.market.share_take_profit_ratio = 1.0;
    let patient = holder_intent(&f, &m, &p, &firms, share);
    assert!(patient.bid.is_some());
    assert!(patient.reasonable_ask.unwrap() > 21.0);
}

/// # Sell Flag
///
/// Daily intents pass the chosen sale to share intents: the selected share
/// is offered without a bid, while another holding and land are unchanged.
#[test]
fn daily_intents_pass_the_sell_flag_to_share_intents() {
    let (mut f, mut m, mut p, mut firms, share) = scenario();
    let mut other = Firm::new(4, "Other".into());
    let other_share = crate::game::share::mint_for_firm(&mut f, &mut other, &mut p[0]);
    other.econ_modules.push(crate::game::econ_module::EconomicModule::new_share_registry(
        crate::game::econ_module::ShareRegistry::default_new(),
    ));
    other.property.get_mut(&other_share).unwrap().quantity = 0.0;
    p[0].property.get_mut(&other_share).unwrap().quantity = 5.0;
    p[0].auction_notes.insert(other_share, AuctionNote { daily: 20.0 / 75.0, ..Default::default() });
    m.set_amv(other_share, 20.0);
    firms.push(other);

    // 200 and 100 in shares: selling the larger holding leaves 100, above 75.
    let chosen = holder_intent(&f, &m, &p, &firms, share);
    assert!(chosen.bid.is_none());
    assert!((chosen.reasonable_ask.unwrap() - 20.0).abs() < 1e-8);
    let kept = holder_intent(&f, &m, &p, &firms, other_share);
    assert!(kept.bid.is_some());

    p[0].property.get_mut(&other_share).unwrap().quantity = 1.0;
    let holding = holder_intent(&f, &m, &p, &firms, share);
    assert!(holding.bid.is_some(), "selling this holding would drop below the saved target");

    p[0].property.get_mut(&other_share).unwrap().quantity = 5.0;
    p[0].controlled = true;
    assert!(!default_intents(&m, &f, &p, &firms).iter().any(|i| i.actor == Actor::Pop(1)));
}

/// # Daily Share Lots
///
/// Several buyers together buy only the seller's daily fraction, counting
/// both of the seller's asks once. Coin and shares are conserved and the
/// same seed repeats.
#[test]
fn share_auction_trades_up_to_ten_percent_of_a_holding_per_day() {
    let (f, m, mut p, firms, share) = scenario();
    p[0].property.get_mut(&share).unwrap().quantity = 100.0;
    let mut firms = firms;
    firms[0].shares_outstanding = 100.0;
    for id in 4..8 {
        let mut b = Pop::new(id);
        b.property.entry(COIN).or_default().quantity = 100000.0;
        p.push(b);
    }
    let mut intents = vec![AuctionIntent {
        actor: Actor::Pop(1), good: share, bid: None,
        reasonable_ask: Some(20.0), unreasonable_ask: Some(20.0),
    }];
    for buyer in [3, 4, 5, 6, 7] {
        intents.push(AuctionIntent {
            actor: Actor::Pop(buyer), good: share, bid: Some(20.0),
            reasonable_ask: None, unreasonable_ask: None,
        });
    }
    let total_coin: f64 = p.iter().map(|x| x.holding(COIN)).sum();
    let mut results = Vec::new();
    for _ in 0..2 {
        let (mut mm, mut pp, mut ff) = (m.clone(), p.clone(), firms.clone());
        let mut rng = StdRng::seed_from_u64(7);
        run_auctions_with(&mut mm, &f, &mut pp, &mut ff, &mut rng, &intents);
        results.push((pp, ff));
    }
    let pp = &results[0].0;
    assert_eq!(pp[0].holding(share), 90.0);
    assert_eq!(pp.iter().map(|x| x.holding(share)).sum::<f64>(), 100.0);
    assert!((pp.iter().map(|x| x.holding(COIN)).sum::<f64>() - total_coin).abs() < 1e-6);
    for (a, b) in pp.iter().zip(&results[1].0) {
        assert_eq!(a.holding(share), b.holding(share));
        assert_eq!(a.holding(COIN), b.holding(COIN));
    }

    // One buyer with little spare coin buys fewer units.
    let (mut mm, mut pp, mut ff) = (m.clone(), p.clone(), firms.clone());
    pp[1].property.get_mut(&COIN).unwrap().quantity = 600.0;
    let mut rng = StdRng::seed_from_u64(7);
    run_auctions_with(&mut mm, &f, &mut pp, &mut ff, &mut rng, &intents[..2]);
    assert_eq!(pp[1].holding(share), 3.0);

    assert_eq!(share_lot(5.0, 0.10), 1.0);
    assert_eq!(share_lot(1.0, 0.10), 1.0);
    assert_eq!(share_lot(0.5, 0.10), 0.0);
    assert_eq!(share_lot(80.0, 0.10), 8.0);
}

/// # Land Lots
///
/// Land auctions still trade one unit for each bid.
#[test]
fn land_auction_still_trades_one_unit_per_bid() {
    let (mut f, mut m, mut p, mut firms, share) = scenario();
    let mut land = f.goods.get(&share).unwrap().clone();
    land.id = 68;
    land.name = "land".into();
    land.tags = [GoodTag::Auctioned].into_iter().collect();
    f.goods.insert(68, land);
    m.set_amv(68, 20.0);
    p[0].property.entry(68).or_default().quantity = 100.0;
    let intents = vec![
        AuctionIntent { actor: Actor::Pop(1), good: 68, bid: None, reasonable_ask: Some(20.0), unreasonable_ask: None },
        AuctionIntent { actor: Actor::Pop(3), good: 68, bid: Some(20.0), reasonable_ask: None, unreasonable_ask: None },
    ];
    let mut rng = StdRng::seed_from_u64(7);
    run_auctions_with(&mut m, &f, &mut p, &mut firms, &mut rng, &intents);
    assert_eq!(p[1].holding(68), 1.0);
}

/// # Share Trading Tech
///
/// The share-trading feature follows its tech: before discovery holders keep
/// one-unit trades and their ordinary asks; after discovery the new rules apply.
#[test]
fn share_trading_rules_follow_their_tech() {
    let (mut f, mut m, mut p, mut firms, share) = scenario();
    let mut later = crate::game::tech::Technology::new(145, "exchange", 100.0, &[]);
    later.features = vec![SHARE_TRADING_FEATURE.into()];
    let mut tree = crate::game::techtree::TechTree::new();
    tree.insert_techs(std::collections::BTreeMap::from([(145, later)])).unwrap();
    f.tech_tree = tree;

    p[0].property.get_mut(&COIN).unwrap().quantity = 0.0;
    let locked = holder_intent(&f, &m, &p, &firms, share);
    assert!((locked.reasonable_ask.unwrap() - 20.0).abs() < 1e-8);

    p[0].property.get_mut(&share).unwrap().quantity = 100.0;
    let intents = vec![
        AuctionIntent { actor: Actor::Pop(1), good: share, bid: None, reasonable_ask: Some(20.0), unreasonable_ask: None },
        AuctionIntent { actor: Actor::Pop(3), good: share, bid: Some(20.0), reasonable_ask: None, unreasonable_ask: None },
    ];
    let mut rng = StdRng::seed_from_u64(7);
    run_auctions_with(&mut m, &f, &mut p, &mut firms, &mut rng, &intents);
    assert_eq!(p[0].holding(share), 99.0);

    f.tech_tree = {
        let mut root = crate::game::tech::Technology::new(100, "root", 0.0, &[]);
        root.start = true;
        root.features = vec![SHARE_TRADING_FEATURE.into()];
        let mut tree = crate::game::techtree::TechTree::new();
        tree.insert_techs(std::collections::BTreeMap::from([(100, root)])).unwrap();
        tree
    };
    firms[0].shares_outstanding = 100.0;
    m.set_amv(share, 20.0);
    run_auctions_with(&mut m, &f, &mut p, &mut firms, &mut rng, &intents);
    assert!(p[0].holding(share) < 98.0);

    let world = Factuals::load_from_path(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/world")).unwrap();
    let root = world.get_tech_tree().get_tech(100).unwrap();
    for feature in [SHARE_TRADING_FEATURE, "econ_module:share_registry", "share_cap:*10"] {
        assert!(root.features.iter().any(|x| x == feature), "{feature} is on root");
    }
}
