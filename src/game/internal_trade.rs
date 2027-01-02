//! Off-market internal transfers and first-dibs supply between parents and subsidiaries.
//!
//! Runs in `Market::market_day` after firms post their morning offers and before
//! the open module/market shopping phases:
//! - **Highly integrated (`effective_control >= internal_transfer_min_control`, default 0.80):**
//!   direct internal transfers of needed production inputs between parent and
//!   child at prevailing market price, keeping each firm's P&L clean while
//!   reducing posted offers and staying excluded from open-market price/volume discovery.
//! - **Moderate ties (`first_dibs_min_control <= effective_control < internal_transfer_min_control`, default 0.30..0.80):**
//!   first-dibs purchases off each other's posted offers at prevailing market
//!   price before the open market shops.
//!
//! All trades strictly conserve coin and goods.

use std::collections::{BTreeMap};
use crate::game::util::HashSet;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::pop::SellOffer;
use crate::game::process::InputType;

/// Summary of off-market parent/subsidiary trades executed on one market day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InternalTradeSummary {
    pub internal_transfers: usize,
    pub first_dibs_trades: usize,
    pub units_moved: f64,
    pub coin_moved: f64,
    /// Executed off-market pairs `(buyer_firm_id, seller_firm_id, coin_moved)`.
    pub pairs: Vec<(usize, usize, f64)>,
}

/// Computes each required non-time, non-currency input good that `firm` needs
/// for today's planned production runs, net of what `firm` already holds.
fn needed_inputs(
    firm: &Firm,
    factuals: &Factuals,
    currencies: &[usize],
    banned: &HashSet<usize>,
) -> BTreeMap<usize, f64> {
    let mut need: BTreeMap<usize, f64> = BTreeMap::new();
    for line in firm.production_lines() {
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        let runs = line.target.unwrap_or(line.attempted).max(0.0);
        if runs <= 1e-9 {
            continue;
        }
        for inp in &proc.inputs {
            if inp.good == TIME
                || inp.is_optional()
                || currencies.contains(&inp.good)
                || banned.contains(&inp.good)
                || !matches!(inp.input_type, InputType::Destroyed | InputType::Consumed)
            {
                continue;
            }
            *need.entry(inp.good).or_insert(0.0) += inp.amount * runs;
        }
    }
    // Subtract stock the firm already holds.
    let mut net = BTreeMap::new();
    for (good, gross) in need {
        let short = (gross - firm.holding(good)).max(0.0);
        if short >= 1.0 {
            net.insert(good, short.floor());
        }
    }
    net
}

/// Executes one directed off-market purchase of `good` from `seller_at` to
/// `buyer_at` at prevailing `market.price(good)`, reducing `seller`'s posted
/// offers in `offers`. When `allow_unoffered_surplus` is true (highly integrated
/// tier), the transfer may also draw on un-offered output stock held by `seller`
/// (never taking goods `seller` itself needs as inputs).
///
/// Returns `(units_moved, coin_moved)`.
#[allow(clippy::too_many_arguments)]
fn execute_pair_good(
    buyer_at: usize,
    seller_at: usize,
    good: usize,
    want_units: f64,
    coin: usize,
    price: f64,
    allow_unoffered_surplus: bool,
    firms: &mut [Firm],
    offers: &mut [SellOffer],
    seller_own_needs: &HashSet<usize>,
    wage: bool,
) -> (f64, f64) {
    if buyer_at == seller_at || want_units < 1.0 || !(price.is_finite() && price > 0.0) {
        return (0.0, 0.0);
    }
    let seller_actor = Actor::Firm(firms[seller_at].id);

    // Available units on posted offers from seller for this good.
    let offered_avail: f64 = offers
        .iter()
        .filter(|o| o.seller == seller_actor && o.good == good && o.amount > 0.0)
        .map(|o| o.amount)
        .sum();

    let seller_avail = firms[seller_at]
        .property
        .get(&good)
        .map_or(0.0, |row| row.available());
    let max_avail = if allow_unoffered_surplus && !seller_own_needs.contains(&good) {
        seller_avail
    } else {
        offered_avail.min(seller_avail)
    };
    let funds = if wage && firms[buyer_at].checking_bank_account().is_some() {
        firms[buyer_at].holding(coin)
            + {
                let buyer = Actor::Firm(firms[buyer_at].get_id());
                let balance = firms[buyer_at].checking_balance();
                crate::game::econ_module::checking_pay::checking_spendable(
                    &crate::game::econ_module::checking_pay::SliceBooks::new(&mut [], firms),
                    buyer, seller_actor, balance, coin, false,
                )
            }
    } else {
        firms[buyer_at].holding(coin)
    };
    let affordable = (funds / price).floor();
    let units = want_units.min(max_avail.floor()).min(affordable);
    if units < 1.0 {
        return (0.0, 0.0);
    }
    let cost = units * price;
    if funds + 1e-9 < cost {
        return (0.0, 0.0);
    }

    // Move goods seller -> buyer and coin buyer -> seller (strictly conserving both).
    // Labor sold between related firms is a wage: checking pays first.
    let use_checking = firms[buyer_at].checking_bank_account().is_some() && wage;
    let (taken_goods, paid_coin) = if use_checking {
        let g = firms[seller_at].release_good(good, units);
        if g <= 0.0 {
            return (0.0, 0.0);
        }
        let buyer = Actor::Firm(firms[buyer_at].get_id());
        let seller = Actor::Firm(firms[seller_at].get_id());
        let from_checking = crate::game::econ_module::checking_pay::pay_checking_portion(
            &mut crate::game::econ_module::checking_pay::SliceBooks::new(&mut [], firms),
            buyer, seller, coin, g * price, false,
        );
        let rest = (g * price - from_checking).max(0.0);
        let cash = firms[buyer_at].release_good(coin, rest);
        let c = from_checking + cash;
        if c <= 0.0 {
            firms[seller_at].receive_good(good, g);
            return (0.0, 0.0);
        }
        firms[buyer_at].receive_good(good, g);
        firms[seller_at].receive_good(coin, cash);
        firms[seller_at].budget.sold_value += c;
        firms[seller_at].property.entry(good).or_default().sold += g;
        (g, c)
    } else if buyer_at < seller_at {
        let (left, right) = firms.split_at_mut(seller_at);
        let buyer = &mut left[buyer_at];
        let seller = &mut right[0];
        let g = seller.release_good(good, units);
        if g <= 0.0 {
            return (0.0, 0.0);
        }
        let c = buyer.release_good(coin, g * price);
        if c <= 0.0 {
            seller.receive_good(good, g);
            return (0.0, 0.0);
        }
        buyer.receive_good(good, g);
        seller.receive_good(coin, c);
        seller.budget.sold_value += c;
        seller.property.entry(good).or_default().sold += g;
        (g, c)
    } else {
        let (left, right) = firms.split_at_mut(buyer_at);
        let seller = &mut left[seller_at];
        let buyer = &mut right[0];
        let g = seller.release_good(good, units);
        if g <= 0.0 {
            return (0.0, 0.0);
        }
        let c = buyer.release_good(coin, g * price);
        if c <= 0.0 {
            seller.receive_good(good, g);
            return (0.0, 0.0);
        }
        buyer.receive_good(good, g);
        seller.receive_good(coin, c);
        seller.budget.sold_value += c;
        seller.property.entry(good).or_default().sold += g;
        (g, c)
    };

    // Reduce seller's posted offers by up to taken_goods so open market only sees the remainder.
    let mut trim = taken_goods;
    for offer in offers
        .iter_mut()
        .filter(|o| o.seller == seller_actor && o.good == good && o.amount > 0.0)
    {
        if trim <= 1e-9 {
            break;
        }
        let cut = offer.amount.min(trim);
        offer.amount -= cut;
        trim -= cut;
    }

    (taken_goods, paid_coin)
}

/// Runs off-market internal transfers (highly integrated) and first-dibs
/// purchases (moderate ties) between parents and subsidiaries.
///
/// Called in `Market::market_day` right after firm offers are posted and filtered,
/// before open module/market shopping. Excluded from open-market price/volume
/// discovery.
pub fn run_off_market_supply(
    market: &Market,
    factuals: &Factuals,
    firms: &mut [Firm],
    offers: &mut Vec<SellOffer>,
    banned: &HashSet<usize>,
) -> InternalTradeSummary {
    run_off_market_supply_with_ties(market, factuals, firms, offers, banned, &[])
}

/// Same as [`run_off_market_supply`], plus additional bidirectional first-dibs
/// firm pairs (such as active Partnerships and Association/Trust/Guild <-> member links).
pub fn run_off_market_supply_with_ties(
    market: &Market,
    factuals: &Factuals,
    firms: &mut [Firm],
    offers: &mut Vec<SellOffer>,
    banned: &HashSet<usize>,
    extra_first_dibs_links: &[(usize, usize)],
) -> InternalTradeSummary {
    let mut summary = InternalTradeSummary::default();
    let Some(coin) = market.principal() else {
        return summary;
    };
    let cfg = &factuals.config.firm.subfirm;

    // Map firm_id -> slice index for live non-foreign firms.
    let mut idx_of: BTreeMap<usize, usize> = BTreeMap::new();
    for (at, firm) in firms.iter().enumerate() {
        if !firm.is_dead() && !firm.is_foreign_trader() {
            idx_of.insert(firm.id, at);
        }
    }

    // Precompute each firm's own required input goods so internal transfers never
    // strip a supplier of goods it needs for its own production lines.
    let mut own_inputs: BTreeMap<usize, HashSet<usize>> = BTreeMap::new();
    for (&fid, &at) in &idx_of {
        let mut set = HashSet::default();
        for line in firms[at].production_lines() {
            if let Some(proc) = factuals.get_process(line.process) {
                for inp in &proc.inputs {
                    if !inp.is_optional() && inp.good != TIME {
                        set.insert(inp.good);
                    }
                }
            }
        }
        own_inputs.insert(fid, set);
    }

    // Partition links into highly integrated (>= internal_transfer_min_control)
    // and moderate ties (first_dibs_min_control..internal_transfer_min_control),
    // preserving deterministic BTreeMap (parent_id, child_id) order.
    let mut integrated_links: Vec<(usize, usize)> = Vec::new();
    let mut first_dibs_links: Vec<(usize, usize)> = Vec::new();
    for (&(parent_id, child_id), &ctrl) in &market.ownership_graph.effective_control {
        if !idx_of.contains_key(&parent_id) || !idx_of.contains_key(&child_id) {
            continue;
        }
        if ctrl + 1e-12 >= cfg.internal_transfer_min_control {
            integrated_links.push((parent_id, child_id));
        } else if ctrl + 1e-12 >= cfg.first_dibs_min_control {
            first_dibs_links.push((parent_id, child_id));
        }
    }

    // Append extra mutual/partnership bidirectional first-dibs ties (deduplicated).
    let mut seen_first_dibs: HashSet<(usize, usize)> = first_dibs_links
        .iter()
        .map(|&(a, b)| if a < b { (a, b) } else { (b, a) })
        .collect();
    let integrated_set: HashSet<(usize, usize)> = integrated_links
        .iter()
        .map(|&(a, b)| if a < b { (a, b) } else { (b, a) })
        .collect();
    for &(a, b) in extra_first_dibs_links {
        if a == b || !idx_of.contains_key(&a) || !idx_of.contains_key(&b) {
            continue;
        }
        let norm = if a < b { (a, b) } else { (b, a) };
        if !integrated_set.contains(&norm) && seen_first_dibs.insert(norm) {
            first_dibs_links.push((a, b));
        }
    }

    // Pass 1: Highly integrated internal transfers (both directions: child -> parent and parent -> child).
    for (parent_id, child_id) in integrated_links {
        let p_at = idx_of[&parent_id];
        let c_at = idx_of[&child_id];
        for (buyer_at, seller_at, seller_id) in [(p_at, c_at, child_id), (c_at, p_at, parent_id)] {
            let needs = needed_inputs(&firms[buyer_at], factuals, &market.currencies, banned);
            let seller_needs = &own_inputs[&seller_id];
            for (good, want) in needs {
                let price = market.price(good);
                let (u, c) = execute_pair_good(
                    buyer_at,
                    seller_at,
                    good,
                    want,
                    coin,
                    price,
                    true,
                    firms,
                    offers,
                    seller_needs,
                    crate::game::econ_module::checking_pay::is_wage_good(factuals, good),
                );
                if u > 0.0 {
                    summary.internal_transfers += 1;
                    summary.units_moved += u;
                    summary.coin_moved += c;
                    summary.pairs.push((firms[buyer_at].id, seller_id, c));
                }
            }
        }
    }

    // Pass 2: Moderate-tie first dibs (posted offers only, both directions).
    for (parent_id, child_id) in first_dibs_links {
        let p_at = idx_of[&parent_id];
        let c_at = idx_of[&child_id];
        for (buyer_at, seller_at, seller_id) in [(p_at, c_at, child_id), (c_at, p_at, parent_id)] {
            let needs = needed_inputs(&firms[buyer_at], factuals, &market.currencies, banned);
            let seller_needs = &own_inputs[&seller_id];
            for (good, want) in needs {
                let price = market.price(good);
                let (u, c) = execute_pair_good(
                    buyer_at,
                    seller_at,
                    good,
                    want,
                    coin,
                    price,
                    false,
                    firms,
                    offers,
                    seller_needs,
                    crate::game::econ_module::checking_pay::is_wage_good(factuals, good),
                );
                if u > 0.0 {
                    summary.first_dibs_trades += 1;
                    summary.units_moved += u;
                    summary.coin_moved += c;
                    summary.pairs.push((firms[buyer_at].id, seller_id, c));
                }
            }
        }
    }

    // Drop emptied offers cleanly.
    offers.retain(|o| o.amount > 1e-9);
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::firm::{FirmPRow, ProductionLine};
    use crate::game::good::Good;
    use crate::game::ownership_graph::OwnershipGraph;
    use crate::game::process::{Process, ProcessInput, ProcessOutput};
    use crate::game::share::share_id;

    fn setup_supply_world() -> (Factuals, Market) {
        let mut factuals = Factuals::new();
        let mk = |id: usize, name: &str| Good {
            id,
            name: name.into(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 1.0,
            tags: Default::default(),
            categories: Default::default(),
            storage: Default::default(),
        };
        factuals.goods.insert(1, mk(1, "coin"));
        factuals.goods.insert(2, mk(2, "iron"));
        factuals.goods.insert(3, mk(3, "tools"));

        // Process 10: iron -> tools (parent uses iron).
        let mut p10 = Process::new(10, "smithing", 0);
        p10.inputs.push(ProcessInput::new(2, 1.0, false, InputType::Destroyed, false));
        p10.outputs.push(ProcessOutput { good: 3, amount: 1.0, fixed: false });
        factuals.processes.insert(10, p10);

        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(1, 1.0);
        market.set_amv(2, 4.0); // iron price = 4 coin
        market.set_amv(3, 10.0);
        (factuals, market)
    }

    #[test]
    fn highly_integrated_internal_transfer_moves_goods_at_market_price_and_conserves_all() {
        let (factuals, mut market) = setup_supply_world();
        let mut parent = Firm::new(1, "Parent".into());
        parent.personality.centralization = 1.0; // ctrl = 1.0 >= 0.80
        parent.property.insert(1, FirmPRow::new().with_quantity(500.0));
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));
        parent.add_production_line(ProductionLine {
            process: 10,
            target: Some(15.0),
            inputs: vec![],
            attempted: 15.0,
            completed: 15.0,
        });

        let mut child = Firm::new(2, "IronSub".into());
        child.shares_outstanding = 10.0;
        child.property.insert(1, FirmPRow::new().with_quantity(100.0));
        child.property.insert(2, FirmPRow::new().with_quantity(20.0));

        let mut firms = vec![parent, child];
        market.ownership_graph = OwnershipGraph::build_from_slices(&market, &[], &firms);

        let mut offers = vec![SellOffer {
            seller: Actor::Firm(2),
            good: 2,
            amount: 10.0,
        }];
        let before_coin = firms[0].holding(1) + firms[1].holding(1);
        let before_iron = firms[0].holding(2) + firms[1].holding(2);

        let sum = run_off_market_supply(&market, &factuals, &mut firms, &mut offers, &HashSet::default());
        assert_eq!(sum.internal_transfers, 1);
        assert_eq!(sum.first_dibs_trades, 0);
        assert_eq!(sum.units_moved, 15.0);
        assert!((sum.coin_moved - 60.0).abs() < 1e-9);
        assert_eq!(firms[0].holding(2), 15.0);
        assert_eq!(firms[1].holding(2), 5.0);
        assert!(offers.is_empty(), "all 10 offered units were absorbed");
        assert!(((firms[0].holding(1) + firms[1].holding(1)) - before_coin).abs() < 1e-9);
        assert!(((firms[0].holding(2) + firms[1].holding(2)) - before_iron).abs() < 1e-9);
    }

    #[test]
    fn moderate_tie_first_dibs_buys_only_posted_offers_and_skips_low_control() {
        let (factuals, mut market) = setup_supply_world();
        // Moderate tie: 100% stake, centralization = 0.0 -> desired_integration = 0.50 -> ctrl = 0.50 (in 0.30..0.80).
        let mut parent = Firm::new(1, "ModerateParent".into());
        parent.personality.centralization = 0.0;
        parent.property.insert(1, FirmPRow::new().with_quantity(500.0));
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));
        parent.add_production_line(ProductionLine {
            process: 10,
            target: Some(15.0),
            inputs: vec![],
            attempted: 15.0,
            completed: 15.0,
        });

        let mut child = Firm::new(2, "IronSub".into());
        child.shares_outstanding = 10.0;
        child.property.insert(1, FirmPRow::new().with_quantity(50.0));
        child.property.insert(2, FirmPRow::new().with_quantity(20.0)); // 20 held, but only 8 posted!

        let mut firms = vec![parent, child];
        market.ownership_graph = OwnershipGraph::build_from_slices(&market, &[], &firms);

        let mut offers = vec![SellOffer {
            seller: Actor::Firm(2),
            good: 2,
            amount: 8.0,
        }];
        let sum = run_off_market_supply(&market, &factuals, &mut firms, &mut offers, &HashSet::default());
        assert_eq!(sum.internal_transfers, 0);
        assert_eq!(sum.first_dibs_trades, 1);
        assert_eq!(sum.units_moved, 8.0, "first dibs takes only posted offers");
        assert!((sum.coin_moved - 32.0).abs() < 1e-9);
        assert!(offers.is_empty());

        // Low-control parent (centralization = -0.8 -> desired = 0.1 -> ctrl = 0.1 < 0.30) gets no off-market supply.
        firms[0].personality.centralization = -0.8;
        market.ownership_graph = OwnershipGraph::build_from_slices(&market, &[], &firms);
        let mut offers2 = vec![SellOffer {
            seller: Actor::Firm(2),
            good: 2,
            amount: 5.0,
        }];
        let sum2 = run_off_market_supply(&market, &factuals, &mut firms, &mut offers2, &HashSet::default());
        assert_eq!(sum2.units_moved, 0.0);
        assert_eq!(offers2.len(), 1);
    }
}
