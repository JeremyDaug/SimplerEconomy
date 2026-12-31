//! The nation as a market actor: its bids, purchases of admin and military
//! goods, and its part in the early and late market day.

use crate::game::util::HashMap;

use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::good::GoodTag;
use crate::game::market::Market;
use crate::game::pop::SellOffer;

use super::Nation;
use super::constants::{
    ADMIN_BID_BOOTSTRAP_CEILING, ADMIN_BID_MIN_CEILING, ADMIN_BID_MIN_EFFECTIVENESS,
    ADMIN_BID_OPERATING_FLOOR_SHARE, ADMIN_BID_TAX_NEED_FLOOR_SHARE, ADMIN_SPENDING_PRESSURE,
    ADMIN_SPEND_CAP_SHARE, BID_EASE_FLOOR_SHARE, BID_EASE_TRIGGER, EPS, EPS_LOOSE, EPS_TIGHT, HOUSEHOLDS_PER_ADMIN_UNIT,
    MILITARY_CEILING_MARKUP, MIN_BID, MIN_BID_EASE, MIN_CEILING_UNITS,
    MIN_MILITARY_CEILING, MIN_QUOTE_PRICE, PROVISION_CEILING_MARKUP,
    UNBOUNDED_PROVISION_CEILING,
};

impl Nation {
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
        let seed = market.price(good).max(MIN_QUOTE_PRICE);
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
        let price = market.price(good).max(MIN_QUOTE_PRICE);
        let cap = bid_ceiling.filter(|c| c.is_finite() && *c > 0.0);
        let mut next = bid;
        if let Some(c) = cap {
            if next > c {
                // Ease runaway bids back down to the budget/return ceiling.
                next = c;
            }
        }
        if unmet && power + EPS_TIGHT >= next {
            if cap.map_or(true, |c| next + EPS_TIGHT < c) {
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
                if next > c * BID_EASE_TRIGGER {
                    let ease = config.step.max(MIN_BID_EASE);
                    next = (next * (1.0 - ease)).max(price * BID_EASE_FLOOR_SHARE).max(MIN_BID);
                }
            }
        }
        if config.quote_pull_strength > 0.0 {
            next = crate::game::deal::market_pull(next, price, config.quote_pull_strength, config.quote_pull_scale).max(MIN_BID);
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
    ) -> (super::BorrowOutcome, f64) {
        let Some(coin) = market.principal() else { return (super::BorrowOutcome::default(), 0.0); };
        if want <= 0.0 {
            return (super::BorrowOutcome::default(), 0.0);
        }
        let deal_on = factuals.config.deal.enabled;
        let tick = factuals.config.market.price_tick;
        let price = market.price(good).max(MIN_QUOTE_PRICE);
        let cap = bid_ceiling.filter(|c| c.is_finite() && *c > 0.0);
        let raw_bid = if deal_on { self.nation_bid(market, good) } else { price };
        let bid = match cap {
            Some(c) => raw_bid.min(c),
            None => raw_bid,
        };
        let power = self.buying_power(coin, allow_debt);
        let affordable = if bid > 0.0 { (power / bid).max(0.0) } else { 0.0 };
        let sought = want.min(affordable);

        let mut minted = super::BorrowOutcome::default();
        let mut bought = 0.0;
        let mut paid_total = 0.0;
        let mut still = want;
        let mut priced_out = false;
        let mut min_gap: Option<f64> = None;
        for offer in offers.iter_mut() {
            if still <= EPS_TIGHT { break; }
            if offer.good != good || offer.amount <= 0.0 {
                continue;
            }
            let ask = if deal_on { market.deal_asks.get(&(offer.seller, good)).copied() } else { None };
            let pay = match ask {
                Some(ask) if ask > bid + EPS_TIGHT => {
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
            minted.add(m);
            if take > 0.0 {
                let after = sales.get(&(offer.seller, good)).map(|e| e.1).unwrap_or(0.0);
                paid_total += (after - before).max(0.0);
                bought += take;
                still -= take;
            }
        }
        // Unmet for bid stepping: affordable units it sought but did not get.
        // A shortfall only because the purse could not pay is not a reason to raise.
        let unmet = sought > 0.0 && bought + EPS < sought;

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
            if unmet_sought > EPS {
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
    ) -> (f64, super::BorrowOutcome) {
        if offer.good != good || offer.amount <= 0.0 || still <= 0.0 || price <= 0.0 {
            return (0.0, super::BorrowOutcome::default());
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
            return (0.0, super::BorrowOutcome::default());
        }
        let mut cost = take * price;
        let have = self.holding(coin);
        let mut borrowed = super::BorrowOutcome::default();
        if cost > have {
            if allow_debt {
                borrowed = self.borrow_shortfall_capped_slice(coin, cost - have, firms);
                let avail = have + borrowed.total();
                if avail <= 0.0 {
                    return (0.0, borrowed);
                }
                if cost > avail {
                    take = take.min(avail / price);
                    if take <= 0.0 {
                        return (0.0, borrowed);
                    }
                    cost = take * price;
                }
            } else {
                if have <= 0.0 {
                    return (0.0, super::BorrowOutcome::default());
                }
                take = take.min(have / price);
                if take <= 0.0 {
                    return (0.0, super::BorrowOutcome::default());
                }
                cost = take * price;
            }
        }
        let paid = self.pay_out(coin, cost);
        if paid <= 0.0 {
            return (0.0, borrowed);
        }
        match offer.seller {
            Actor::Pop(id) => {
                let pop = pops.iter_mut().find(|p| p.id == id).expect("seller checked");
                let row = pop.property.get_mut(&good).expect("seller row checked");
                row.spend_aged_first(take);
                row.quantity -= take;
                row.sold += take;
                debug_assert!(row.quantity + EPS >= row.reserved);
                pop.receive_payment(coin, paid);
            }
            Actor::Firm(id) => {
                let firm = firms.iter_mut().find(|f| f.id == id).expect("seller checked");
                {
                    let row = firm.property.get_mut(&good).expect("seller row checked");
                    row.spend_aged_first(take);
                    row.quantity -= take;
                    row.sold += take;
                    debug_assert!(row.quantity + EPS >= row.reserve);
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
        (take, borrowed)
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
        self.buy_admin_goods_booked(market, &Factuals::new(), offers, pops, firms, households, sales, None).total()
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
        let base = (households / HOUSEHOLDS_PER_ADMIN_UNIT).max(0.0);
        let (total_b_need, total_e_need) = self.bureaucracy_needs(households);
        let good_total_need = if good == crate::game::good::BUREAUCRACY {
            total_b_need.max(EPS_LOOSE)
        } else {
            total_e_need.max(EPS_LOOSE)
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
                    .max(ADMIN_BID_MIN_EFFECTIVENESS);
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
        if rev_sum <= EPS_LOOSE && self.revenue_ema <= EPS_LOOSE {
            return ADMIN_BID_BOOTSTRAP_CEILING;
        }

        let tax_admin_need = if good == crate::game::good::BUREAUCRACY {
            if effective_tax_weight > 0.0 {
                (base * effective_tax_weight).max(base * ADMIN_BID_TAX_NEED_FLOOR_SHARE).max(EPS_LOOSE)
            } else {
                0.0
            }
        } else if total_weight > 0.0 && effective_tax_weight > 0.0 {
            total_e_need * (effective_tax_weight / total_weight).min(1.0)
        } else {
            0.0
        };

        let soft_cap = if tax_admin_need > EPS_LOOSE && rev_sum > EPS_LOOSE {
            ADMIN_SPEND_CAP_SHARE * (rev_sum / tax_admin_need)
        } else {
            ADMIN_SPEND_CAP_SHARE * (self.revenue_ema.max(rev_sum) / good_total_need)
        };

        let spending_share = if total_weight > 0.0 {
            (spend_weight_sum / total_weight).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pressured = soft_cap * (1.0 - ADMIN_SPENDING_PRESSURE * spending_share);
        let operating_floor = ((self.revenue_ema.max(rev_sum) / good_total_need) * ADMIN_BID_OPERATING_FLOOR_SHARE).max(ADMIN_BID_MIN_CEILING);
        pressured.max(operating_floor).max(ADMIN_BID_MIN_CEILING)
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
    ) -> super::BorrowOutcome {
        if market.principal().is_none() { return super::BorrowOutcome::default(); }
        let (bureaucracy, enforcement) = self.bureaucracy_needs(households);
        let mut minted = super::BorrowOutcome::default();
        // 111 bureaucracy, 112 enforcement
        for (good, need) in [(crate::game::good::BUREAUCRACY, bureaucracy), (crate::game::good::ENFORCEMENT, enforcement)] {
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
            minted.add(m);
        }
        minted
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
        self.buy_military_goods_booked(market, &Factuals::new(), offers, pops, firms, sales, None).total()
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
    ) -> super::BorrowOutcome {
        let Some(coin) = market.principal() else { return super::BorrowOutcome::default(); };
        let need = self.military.size;
        if need <= 0.0 { return super::BorrowOutcome::default(); }
        let (_, military_budget, _) = self.budget_envelope(coin);
        let mut minted = super::BorrowOutcome::default();
        // One role each: weapon, armor, supplies. Any good with the tag
        // counts. Buy the cheapest offered good of that role up to the
        // shortfall in total holdings of the tag.
        let roles = [GoodTag::Weapon, GoodTag::Armor, GoodTag::MilitarySupply];
        for tag in roles {
            let goods = factuals.goods_with_tag(tag);
            if goods.is_empty() { continue; }
            let have: f64 = goods.iter().map(|&id| self.holding(id)).sum();
            let still = (need - have).max(0.0);
            if still <= 0.0 { continue; }
            // Cheapest offered good of this role, else the first.
            let good = goods.iter().copied().min_by(|a, b| {
                let pa = market.price(*a);
                let pb = market.price(*b);
                pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
            }).unwrap_or(goods[0]);
            let ceiling = (((military_budget / roles.len() as f64) / still.max(MIN_CEILING_UNITS)).max(1.0) * MILITARY_CEILING_MARKUP)
                .min(military_budget.max(MIN_MILITARY_CEILING));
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
            minted.add(m);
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
        self.early_market_day_booked(market, factuals, offers, pops, firms, sales, None).total()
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
    ) -> super::BorrowOutcome {
        let Some(coin) = market.principal() else { return super::BorrowOutcome::default(); };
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
        let mut minted = super::BorrowOutcome::default();
        for (mod_idx, good, target, allow_debt) in provisions {
            if target <= 0.0 { continue; }
            let eff = self
                .module_stats
                .get(mod_idx)
                .map_or(1.0, |s| s.effectiveness)
                .clamp(0.0, 1.0);
            let effective_target = target * eff;
            let still = (effective_target - self.holding(good)).max(0.0);
            if still > 0.0 && rem_budget > EPS_LOOSE {
                let before_bought = self.last_day.goods_bought;
                let est_px = market.price(good).max(MIN_QUOTE_PRICE);
                let ceiling = if rem_budget.is_finite() {
                    (rem_budget / still.max(1.0))
                        .max(est_px * PROVISION_CEILING_MARKUP)
                        .min(rem_budget)
                } else {
                    (est_px * PROVISION_CEILING_MARKUP).max(UNBOUNDED_PROVISION_CEILING)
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
                if affordable_units > EPS {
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
                    minted.add(m);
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

    pub fn late_market_day(&self, market: &Market, factuals: &Factuals, offers: &[SellOffer]) {
        let _ = (self, market, factuals, offers);
    }
}
