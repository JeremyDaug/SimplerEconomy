//! Deal settling, offer hardness, and day records.
//!
//! Split from market.rs.

use crate::game::util::HashMap;

use super::Market;
use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::pop::{Pop, SellOffer};
use crate::game::deal;
use crate::game::config::{CURRENCY_STEP, MIN_PRICE, MarketConfig};
use crate::game::deal::DealGood;
use crate::game::firm::{Firm, buffer_days};
use crate::game::good::TIME;
use crate::game::pop::{ShopBook, grid_down};
use crate::game::process::{InputType, Process};
use crate::game::util::HashSet;
use super::{MarketGood, PopExit, PopRemoval};

impl Market {
    /// # Hard Offers
    ///
    /// The units of each offer in `offers` its seller needs to sell today.
    ///
    /// A seller's need is coin. A firm needs the cost of its next planned
    /// runs, [`Firm::planned_input_cost`] with the first line at least
    /// `firm.min_line_target`, less the tender it holds. A pop needs one
    /// day of its basic desires,
    /// [`Pop::day_savings`], less the tender it holds. A dead firm needs
    /// nothing. That coin over the value of what the seller holds of the
    /// goods it offers at [`Self::price`], at most 1, is the share of each
    /// offer that is hard. A pop holds what it posts. A firm holds its whole
    /// unreserved stock of each good, posted and held back, so a falling
    /// price does not turn every posted unit hard while the firm still has
    /// stock to cover its need. A good's `decay_rate` is the share that
    /// would rot by night, and that is hard too. What is left is soft. For
    /// each day in [`Self::soft_days`] one part in the aging period, see
    /// [`Self::soft_age_period`], of the soft units also counts as hard.
    /// Of a firm's stock, `firm.stock_buffer_days` of its average sales, held
    /// to the days the good keeps, see [`crate::game::firm::buffer_days`],
    /// is never hard: the offer's hard units are held to the rest of the
    /// stock's share of the offer. `factuals` supplies the goods and config,
    /// `pops` and `firms` the sellers. A seller missing from both needs
    /// nothing. Returns the hard units, one per offer, each at most its
    /// amount.
    pub fn hard_offers(
        &self, factuals: &Factuals, pops: &[Pop], firms: &[Firm], offers: &[SellOffer],
    ) -> Vec<f64> {
        let firm_config = &factuals.config.firm;
        // The units a seller holds of an offered good: a firm's whole open stock, a pop's posting.
        let held = |offer: &SellOffer| -> f64 {
            let posted = offer.amount.max(0.0);
            match offer.seller {
                Actor::Firm(id) => firms
                    .iter()
                    .find(|firm| firm.id == id)
                    .and_then(|firm| firm.property.get(&offer.good))
                    .map_or(posted, |row| row.available().max(posted)),
                _ => posted,
            }
        };
        let mut value: HashMap<Actor, f64> = HashMap::default();
        for offer in offers {
            *value.entry(offer.seller).or_insert(0.0) += held(offer) * self.price(offer.good);
        }
        let need: HashMap<Actor, f64> = value
            .keys()
            .map(|&seller| (seller, self.seller_need(factuals, pops, firms, seller)))
            .collect();
        offers
            .iter()
            .map(|offer| {
                let amount = offer.amount.max(0.0);
                let stock = held(offer);
                let worth = value.get(&offer.seller).copied().unwrap_or(0.0);
                let share = if worth > 0.0 {
                    (need.get(&offer.seller).copied().unwrap_or(0.0) / worth).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let rot = factuals.get_good(offer.good).map_or(0.0, |good| good.decay_rate.clamp(0.0, 1.0));
                // A firm's average sales set the stock it keeps off the hard side.
                let sold_avg = match offer.seller {
                    Actor::Firm(id) => firms
                        .iter()
                        .find(|firm| firm.id == id)
                        .and_then(|firm| firm.property.get(&offer.good))
                        .and_then(|row| row.sold_avg),
                    _ => None,
                };
                let keep_days = buffer_days(rot, firm_config.stock_keep_share, firm_config.stock_buffer_days);
                let buffer = sold_avg.map_or(0.0, |avg| (avg * keep_days).min(stock));
                let open_share = if stock > 0.0 { ((stock - buffer) / stock).clamp(0.0, 1.0) } else { 1.0 };
                let open = amount * open_share;
                let base = (amount * (1.0 - (1.0 - share) * (1.0 - rot))).min(open);
                let days = self.soft_days.get(&(offer.seller, offer.good)).copied().unwrap_or(0.0);
                let period = self.soft_age_period(factuals, rot, stock, sold_avg);
                let aged = (open - base).max(0.0) * (days / period).min(1.0);
                (base + aged).min(amount)
            })
            .collect()
    }

    /// # Soft Age Period
    ///
    /// Days unsold soft stock of a good takes to count fully as hard.
    ///
    /// `rot` is the good's `decay_rate`, `stock` the seller's units of it,
    /// and `sold_avg` the seller's average daily sales of it, or `None` when
    /// it has no record. The seller's hold is the smaller of the good's shelf
    /// life, one over `rot`, and its days of cover, `stock` over `sold_avg`.
    /// A good that does not rot or has no sales to cover has no limit on that
    /// side. The period is `market.soft_age_days` times the hold over
    /// `market.soft_age_ref_days`, kept from `market.soft_age_min_scale` to
    /// `market.soft_age_max_scale`. Returns those days, at least 1.
    pub(crate) fn soft_age_period(
        &self, factuals: &Factuals, rot: f64, stock: f64, sold_avg: Option<f64>,
    ) -> f64 {
        let config = &factuals.config.market;
        let shelf = if rot > 0.0 { 1.0 / rot } else { f64::INFINITY };
        let cover = match sold_avg {
            Some(avg) if avg > 1e-9 => stock / avg,
            _ => f64::INFINITY,
        };
        let hold = shelf.min(cover);
        let scale = (hold / config.soft_age_ref_days.max(1e-9))
            .clamp(config.soft_age_min_scale, config.soft_age_max_scale.max(config.soft_age_min_scale));
        (config.soft_age_days * scale).max(1.0)
    }

    /// # Seller Need
    ///
    /// The coin `seller` needs from today's sales, see [`Self::hard_offers`].
    ///
    /// Returns that coin, at least 0.
    pub(crate) fn seller_need(&self, factuals: &Factuals, pops: &[Pop], firms: &[Firm], seller: Actor) -> f64 {
        let tender = |held: &dyn Fn(usize) -> f64| -> f64 {
            self.currencies.iter().map(|&good| held(good) * self.price(good)).sum()
        };
        match seller {
            Actor::Firm(id) => {
                let Some(firm) = firms.iter().find(|firm| firm.id == id) else {
                    return 0.0;
                };
                if firm.is_dead() {
                    return 0.0;
                }
                let floor = factuals.config.firm.min_line_target;
                let runs = firm.planned_input_cost(factuals, self, floor);
                let purse = tender(&|good| firm.property.get(&good).map_or(0.0, |row| row.quantity));
                (runs - purse).max(0.0)
            }
            Actor::Pop(id) => {
                let Some(pop) = pops.iter().find(|pop| pop.id == id) else {
                    return 0.0;
                };
                let purse = tender(&|good| pop.property.get(&good).map_or(0.0, |row| row.quantity));
                (pop.day_savings(self) - purse).max(0.0)
            }
            _ => 0.0,
        }
    }

    /// # Age Soft Offers
    ///
    /// Counts the days each offer has been left with units unsold.
    ///
    /// `posted` is the units each seller posted of each good this morning,
    /// and `left` the offers after the day's takes, `factuals` supplies
    /// `market.soft_age_sale_weight`. A posted offer with units left adds
    /// one day to its row in [`Self::soft_days`], less the share of its
    /// posted units that sold times that weight, so a partial sale slows
    /// the count. One that sold out, and any row not posted today, is
    /// dropped.
    pub(crate) fn age_soft_offers(
        &mut self, factuals: &Factuals, posted: &HashMap<(Actor, usize), f64>, left: &[SellOffer],
    ) {
        let weight = factuals.config.market.soft_age_sale_weight;
        let mut unsold: HashMap<(Actor, usize), f64> = HashMap::default();
        for offer in left {
            *unsold.entry((offer.seller, offer.good)).or_insert(0.0) += offer.amount.max(0.0);
        }
        let mut next = HashMap::default();
        for (&key, &units) in posted {
            let rest = unsold.get(&key).copied().unwrap_or(0.0);
            if units > 0.0 && rest > 1e-9 {
                let sold_share = (1.0 - rest / units).clamp(0.0, 1.0);
                let day = 1.0 - weight * sold_share;
                next.insert(key, self.soft_days.get(&key).copied().unwrap_or(0.0) + day);
            }
        }
        self.soft_days = next;
    }

    /// # Consolidate
    ///
    /// Writes today's offers, bids, exchanges, and payments onto this market.
    ///
    /// `offered` is the units posted for sale, by good. `book` is the units
    /// bid, the units exchanged, the units listed after the morning post,
    /// and the currency paid. Yesterday's offers, bids, volume, and
    /// payments are replaced.
    /// A good offered today replaces its salability with the average of
    /// that share and today's volume over the units offered, posted plus
    /// listed later. A good not offered today keeps its salability. A good
    /// with more sought than offered adds one to its short days. Any other
    /// good's short days return to 0. Each good's average unmet demand
    /// moves one part in `window` toward what was sought less what traded,
    /// at least 0. Each good's smoothed sought, [`MarketGood::sought_avg`],
    /// moves the same way toward what was sought, and its want gap,
    /// [`MarketGood::want_gap`], toward what was wanted less what traded.
    /// `pressure` is `market.pressure_decay` and
    /// `market.chronic_pressure_per_firm`: a short day adds the share of what
    /// was sought that was not offered to [`MarketGood::shortage_pressure`],
    /// any other day multiplies it by the decay, and each chronically short
    /// firm adds its share either way.
    pub(crate) fn consolidate(
        &mut self, offered: &HashMap<usize, f64>, pop_offered: &HashMap<usize, f64>,
        firm_offered: &HashMap<usize, f64>, book: &ShopBook, window: f64, pressure: (f64, f64),
    ) {
        let (decay, chronic_per_firm) = pressure;
        for row in self.goods.values_mut() {
            row.offered = 0.0;
            row.pop_offered = 0.0;
            row.firm_offered = 0.0;
            row.sought = 0.0;
            row.pop_sought = 0.0;
            row.firm_sought = 0.0;
            row.wanted = 0.0;
            row.pop_bought = 0.0;
            row.firm_bought = 0.0;
            row.pop_sold = 0.0;
            row.firm_sold = 0.0;
            row.volume = 0.0;
            row.paid = 0.0;
            row.deal = DealGood::default();
        }
        self.write_deal_day(&book.deal);
        for (&good, &amount) in offered {
            if amount > 0.0 {
                self.goods.entry(good).or_default().offered = amount;
            }
        }
        for (&good, &amount) in pop_offered {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_offered = amount;
            }
        }
        for (&good, &amount) in firm_offered {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_offered = amount;
            }
        }
        for (&good, &amount) in &book.sought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().sought = amount;
            }
        }
        for (&good, &amount) in &book.pop_sought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_sought = amount;
            }
        }
        for (&good, &amount) in &book.wanted {
            if amount > 0.0 {
                self.goods.entry(good).or_default().wanted = amount;
            }
        }
        for (&good, &amount) in &book.firm_sought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_sought = amount;
            }
        }
        for (&good, &amount) in &book.pop_bought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_bought = amount;
            }
        }
        for (&good, &amount) in &book.firm_bought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_bought = amount;
            }
        }
        for (&good, &amount) in &book.pop_sold {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_sold = amount;
            }
        }
        for (&good, &amount) in &book.firm_sold {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_sold = amount;
            }
        }
        for (&good, &amount) in &book.volume {
            if amount > 0.0 {
                self.goods.entry(good).or_default().volume = amount;
            }
        }
        for (&good, &amount) in &book.paid {
            if amount > 0.0 {
                self.goods.entry(good).or_default().paid = amount;
            }
        }
        // Supply offered today averages the stored share with today's sell-through.
        for (good, row) in self.goods.iter_mut() {
            let listed = row.offered + book.raised.get(good).copied().unwrap_or(0.0);
            if listed > 0.0 {
                row.salability = (row.salability + row.volume / listed) / 2.0;
                debug_assert!(row.salability.is_finite() && row.salability <= 1.0 + 1e-9);
            }
            row.short_days = if row.sought > row.offered + 1e-9 {
                row.short_days + 1
            } else {
                0
            };
            row.shortage_pressure = if row.sought > row.offered + 1e-9 {
                row.shortage_pressure + (row.sought - row.offered) / row.sought
            } else {
                row.shortage_pressure * decay.clamp(0.0, 1.0)
            } + chronic_per_firm.max(0.0) * row.chronic_firms as f64;
            row.sought_avg += (row.sought - row.sought_avg) / window.max(1.0);
            let wanted_gap = (row.wanted.max(row.sought) - row.volume).max(0.0);
            row.want_gap += (wanted_gap - row.want_gap) / window.max(1.0);
            row.trade_days = if row.volume > 0.0 { row.trade_days + 1 } else { 0 };
            let unmet = (row.sought - row.volume).max(0.0);
            row.unmet += (unmet - row.unmet) / window.max(1.0);
        }
    }

    /// # Record Keeping
    ///
    /// Rolls member output, consumption, and rot into this market's goods.
    ///
    /// `pops` and `firms` are the world's actors. Only members listed on
    /// this market are counted, pops then firms, each lowest id first, so
    /// the same day always gives the same sums. Production, consumption,
    /// and decay are replaced by today's sums, and so are what pops made by
    /// subsistence and what they consumed for desires. Stock, offers, and prices are
    /// left to their own writers. [`Self::move_prices`] runs after the
    /// rollup.
    pub fn record_keeping(
        &mut self,
        factuals: &Factuals,
        pops: &HashMap<usize, Pop>,
        firms: &HashMap<usize, Firm>,
    ) {
        for row in self.goods.values_mut() {
            row.production = 0.0;
            row.pop_production = 0.0;
            row.firm_production = 0.0;
            row.consumption = 0.0;
            row.pop_consumption = 0.0;
            row.firm_consumption = 0.0;
            row.pop_decayed = 0.0;
            row.firm_decayed = 0.0;
            row.decayed = 0.0;
            row.subsisted = 0.0;
            row.eaten = 0.0;
        }
        let mut pop_ids: Vec<usize> = self.pops.iter().copied().collect();
        pop_ids.sort_unstable();
        let mut firm_ids: Vec<usize> = self.firms.iter().copied().collect();
        firm_ids.sort_unstable();
        for id in pop_ids {
            let pop = pops
                .get(&id)
                .unwrap_or_else(|| panic!("pop {id} is not in the record set"));
            for (&good_id, row) in &pop.property {
                debug_assert!(row.produced.is_finite() && row.produced >= 0.0);
                debug_assert!(row.consumed.is_finite() && row.consumed >= 0.0);
                debug_assert!(row.spent.is_finite() && row.spent >= 0.0);
                debug_assert!(row.lost.is_finite() && row.lost >= 0.0);
                let market_row = self.goods.entry(good_id).or_default();
                // Decay stays on `decayed`. The ledger destroys `consumption`
                // and `decayed` separately, so lost units must not be in both.
                let used = row.consumed + row.spent;
                market_row.production += row.produced;
                market_row.pop_production += row.produced;
                market_row.consumption += used;
                market_row.pop_consumption += used;
                market_row.decayed += row.lost;
                market_row.pop_decayed += row.lost;
                market_row.subsisted += row.subsisted;
                market_row.eaten += row.consumed;
            }
        }
        for id in firm_ids {
            let Some(firm) = firms.get(&id) else { continue; };
            for (&good_id, row) in &firm.property {
                debug_assert!(row.produced.is_finite() && row.produced >= 0.0);
                debug_assert!(row.consumed.is_finite() && row.consumed >= 0.0);
                debug_assert!(row.spent.is_finite() && row.spent >= 0.0);
                debug_assert!(row.lost.is_finite() && row.lost >= 0.0);
                let market_row = self.goods.entry(good_id).or_default();
                let used = row.consumed + row.spent;
                market_row.production += row.produced;
                market_row.firm_production += row.produced;
                market_row.consumption += used;
                market_row.firm_consumption += used;
                market_row.decayed += row.lost;
                market_row.firm_decayed += row.lost;
            }
        }
        self.move_prices(factuals);
    }

    /// # Move Prices
    ///
    /// Moves one abstract value per good.
    ///
    /// `factuals` supplies the processes and the `market.*` keys. First each
    /// good's [`MarketGood::cap_lift`] moves. On a day with more sought than
    /// offered it rises `market.cap_lift_step` times the unmet share of
    /// what was sought, up to `market.cap_lift_max`. On any other day it
    /// falls `market.cap_lift_fall`, down to 0. A good with volume above 0,
    /// or with a stored value and more sought than offered, is priced by
    /// [`banded_price`], so a price rises only when more is sought than
    /// all that was offered and falls only when less is sought than the
    /// hard offers plus `market.soft_fall_share` of the soft part, see
    /// [`MarketGood::soft_offered`]. A rise
    /// stops at its cost, see [`capped_rise`], only while nothing has sold.
    /// A good that traded is free of that cap. A good with a stored value,
    /// volume 0 and sought under that same floor is priced by
    /// [`unsold_price`] against the floor. Any other good with a stored
    /// value keeps its morning value. A good with volume 0,
    /// posted supply or demand and no value opens at [`opening_price`]. The
    /// principal currency is not moved, and neither is an auctioned good,
    /// which keeps whatever value it has, [`Self::price`] reads one unit of
    /// time when it has none. A value this pass writes is at least
    /// [`MIN_PRICE`]. Every value is read before any is written, so one
    /// good's new value does not feed the next.
    ///
    /// With `deal.enabled`, a good with a stored value is then pulled, see
    /// [`crate::game::deal::pull`], toward its effective price. On a day that
    /// traded that is the volume-weighted trade price, and the pull adds to
    /// the move above. On a day with no trade it is the middle of the mean
    /// bid of affordable unmet buyers, see [`DealGood::stand_in_bid`], and
    /// the highest ask standing, or the market price when none stands, and
    /// the larger of the core move and the pull moves the price, never
    /// both. With no such bid the pull is 0.
    pub(crate) fn move_prices(&mut self, factuals: &Factuals) {
        let gain = factuals.config.market.price_gain;
        let cap = factuals.config.market.price_cap;
        let margin = factuals.config.market.cost_margin;
        let fall = factuals.config.market.unsold_fall;
        let soft_fall_share = factuals.config.market.soft_fall_share;
        let _stab_weight = factuals.config.market.price_stab_weight;
        let tick = factuals.config.market.price_tick;
        let deal_on = factuals.config.deal.enabled;
        let (_pull_rate, _pull_cap) = (factuals.config.deal.pull_rate, factuals.config.deal.pull_cap);
        let _damp = factuals.config.market.no_trade_damp;
        let _core_weight = factuals.config.market.core_weight;
        let mut moves: Vec<(usize, f64, f64, bool)> = Vec::new();
        let mut damped: Vec<usize> = Vec::new();
        // The highest ask standing for each good this morning. A price that
        // moves to an unmet ask goes to the highest, so the cheapest seller
        // alone does not drag it down.
        let mut highest_ask: HashMap<usize, f64> = HashMap::default();
        for (&(_, good), &ask) in &self.deal_asks {
            let row = highest_ask.entry(good).or_insert(ask);
            *row = row.max(ask);
        }
        debug_assert!(gain.is_finite() && gain > 0.0);
        debug_assert!(cap.is_finite() && cap > 0.0 && cap <= 1.0);
        let step = factuals.config.market.cap_lift_step;
        let lift_fall = factuals.config.market.cap_lift_fall;
        let lift_max = factuals.config.market.cap_lift_max;
        for row in self.goods.values_mut() {
            row.cap_lift = if row.sought > row.offered + 1e-9 {
                let unmet = (row.sought - row.offered) / row.sought;
                (row.cap_lift + step * unmet).min(lift_max)
            } else {
                (row.cap_lift - lift_fall).max(0.0)
            };
        }
        let mut priced = Vec::new();
        for good in self.goods_to_price() {
            if self.principal() == Some(good) || factuals.is_auctioned(good) {
                continue;
            }
            let Some(row) = self.goods.get(&good) else {
                continue;
            };
            debug_assert!(row.sought.is_finite() && row.sought >= 0.0);
            debug_assert!(row.offered.is_finite() && row.offered >= 0.0);
            debug_assert!(row.volume.is_finite() && row.volume >= 0.0);
            let cost = self.dearest_unit_cost(factuals, good);
            // A good nobody sold rises while it is short and falls slowly while it is offered.
            let opening = row.volume == 0.0 && self.stored_amv(good).is_none();
            let next = if opening {
                row.is_active().then(|| opening_price(cost, self.time_price, margin))
            } else {
                let morning = self.price(good);
                let hard = (row.offered - row.soft_offered).max(0.0);
                let _floor = hard + soft_fall_share * (row.offered - hard).max(0.0);
                // Independent pricing. The market price is the average of
                // the prices that cleared today, or the book midpoint when
                // nothing cleared. The core step is set aside; the book
                // leads.
                let traded = (row.volume > 0.0 && row.deal.traded_value > 0.0)
                    .then(|| row.deal.traded_value / row.volume);
                let bid = row.deal.stand_in_bid.filter(|b| *b > 0.0);
                let ask = highest_ask.get(&good).copied();
                let next = if let Some(avg) = traded {
                    avg
                } else {
                    match (bid, ask) {
                        (Some(bid), Some(ask)) => (bid + ask) / 2.0,
                        (Some(bid), None) => bid,
                        (None, Some(ask)) => ask,
                        // Offered and unsought with no book: fall, so a
                        // price above every buyer does not hold forever.
                        (None, None) if row.offered > 0.0 && row.sought <= 0.0 => {
                            // No bid at all: fall by the deal step max so a
                            // price above every buyer reaches them in weeks,
                            // not a year.
                            morning * (1.0 - factuals.config.deal.step_max.max(fall))
                        }
                        (None, None) => morning,
                    }
                };
                let core = 0.0;
                let eff_term = 0.0;
                moves.push((good, core, eff_term, traded.is_none() && bid.is_some()));
                if deal_on && row.deal.buyable && row.volume <= 0.0 && next != morning {
                    damped.push(good);
                }
                Some(next)
            };
            if let Some(amv) = next {
                let morning = if opening { amv } else { self.price(good) };
                priced.push((good, on_tick(morning, amv, tick)));
            }
        }
        for good in damped {
            if let Some(row) = self.goods.get_mut(&good) {
                row.deal.damped = true;
            }
        }
        for (good, core, pulled, stand_in) in moves {
            if let Some(row) = self.goods.get_mut(&good) {
                row.deal.core_move = core;
                row.deal.pull_move = pulled;
                row.deal.stand_in_used = stand_in;
            }
            if stand_in {
                self.deal_stats.stand_in_goods += 1;
            }
        }
        let window = factuals.config.market.unmet_window_days.max(1.0);
        let memory = factuals.config.market.price_memory_days.max(1.0);
        for (good, amv) in priced {
            let morning = self.price(good);
            let change = if morning > 1e-12 { (amv - morning) / morning } else { 0.0 };
            if let Some(row) = self.goods.get_mut(&good) {
                row.price_trend += (change - row.price_trend) / window;
            }
            let amv = amv.max(MIN_PRICE);
            debug_assert!(amv.is_finite() && amv >= MIN_PRICE);
            self.amv.insert(good, amv);
            if let Some(row) = self.goods.get_mut(&good) {
                row.recent_price = if row.recent_price > 0.0 {
                    row.recent_price + (amv - row.recent_price) / memory
                } else {
                    amv
                };
            }
        }
    }

    /// # Goods To Price
    ///
    /// Goods [`Self::move_prices`] reprices.
    ///
    /// A good with a stored abstract value comes first. A good that
    /// [`MarketGood::is_active`] follows. Time is left out. A good is listed
    /// once. Returns that list.
    fn goods_to_price(&self) -> Vec<usize> {
        let mut goods = Vec::new();
        let mut push = |id: usize| {
            if id != TIME && !goods.contains(&id) {
                goods.push(id);
            }
        };
        for &good in self.amv.keys() {
            push(good);
        }
        for (&good, row) in &self.goods {
            if row.is_active() {
                push(good);
            }
        }
        goods
    }

    /// # Dearest Unit Cost
    ///
    /// The highest input cost of one unit of `good`, in abstract value.
    ///
    /// Each process that outputs `good` costs the inputs that are not
    /// optional and not factors, at [`Self::price`], divided by how much
    /// of `good` one iteration makes. A subsistence process gives its time
    /// in household-days, so its time counts at [`Process::time_scale`].
    /// Other outputs are not credited. A method with no such cost is left
    /// out. An auctioned input is never priced on the open market, so it
    /// reads [`Self::price`] as one unit of time, [`Self::time_price`], and
    /// its cost stays fixed. Returns that cost, or `None` when every method
    /// is free or none make the good.
    fn dearest_unit_cost(&self, factuals: &Factuals, good: usize) -> Option<f64> {
        let mut dearest = None;
        for process in factuals.each_process() {
            let made: f64 = process
                .outputs
                .iter()
                .filter(|row| row.good == good)
                .map(|row| row.amount)
                .sum();
            if made <= 0.0 {
                continue;
            }
            let mut cost = 0.0;
            for input in &process.inputs {
                if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                    continue;
                }
                debug_assert!(input.amount.is_finite() && input.amount > 0.0);
                let price = self.price(input.good);
                // Capital is not consumed. Charge its use wear, its decay
                // rate when it has no wear, floored at 0.01, so even free
                // capital repays over 100 days.
                let charge = if matches!(input.input_type, InputType::Capital) {
                    let wear = factuals.get_good(input.good).map_or(0.0, |good| good.working_decay());
                    price * deal::wear_rate(wear, 0.01)
                } else if input.good == TIME {
                    // A subsistence process counts time in household-days.
                    price * process.time_scale(factuals)
                } else {
                    price
                };
                cost += input.amount * charge;
            }
            if cost <= 0.0 {
                continue;
            }
            let unit = cost / made;
            debug_assert!(unit.is_finite() && unit > 0.0);
            dearest = Some(dearest.map_or(unit, |best: f64| best.max(unit)));
        }
        dearest
    }

    /// # Rebalance Capped
    ///
    /// Scales capped pops so their people sum to the market ceiling.
    ///
    /// `pops` are the world's pops. A pop with no [`Pop::population_cap`]
    /// is left out. The ceiling is the sum of the caps that remain, in
    /// people. When the people in those pops are above that sum, every
    /// capped household count is multiplied by the same factor. A slower
    /// pop then holds a smaller share than a faster one. A total at or
    /// under the ceiling is left as it is.
    pub fn rebalance_capped(&self, pops: &mut HashMap<usize, Pop>) {
        let mut ceiling = 0.0;
        let mut people = 0.0;
        let mut capped = Vec::new();
        for &id in &self.pops {
            let pop = pops
                .get(&id)
                .unwrap_or_else(|| panic!("pop {id} is not in the rebalance set"));
            let Some(cap) = pop.population_cap else {
                continue;
            };
            debug_assert!(
                cap.is_finite() && cap >= 0.0,
                "population cap must be finite and >= 0, got {cap}"
            );
            let headcount = pop.demographics.total_population();
            debug_assert!(headcount.is_finite() && headcount >= 0.0);
            ceiling += cap;
            people += headcount;
            capped.push(id);
        }
        if people <= ceiling {
            return;
        }
        let factor = ceiling / people;
        for id in capped {
            let pop = pops
                .get_mut(&id)
                .unwrap_or_else(|| panic!("pop {id} is not in the rebalance set"));
            pop.demographics.household.count *= factor;
        }
    }

    /// # Prune Under One
    ///
    /// Unlists member pops whose household count is under 1.
    ///
    /// `pops` are the world's pops. Each removal is
    /// [`PopExit::UnderOneHousehold`]. The pop stays in `pops`. The caller
    /// drops the actor.
    pub fn prune_under_one(&mut self, pops: &HashMap<usize, Pop>) {
        let gone: Vec<usize> = self
            .pops
            .iter()
            .copied()
            .filter(|&id| {
                pops.get(&id)
                    .is_some_and(|pop| pop.demographics.household.count < 1.0)
            })
            .collect();
        for id in gone {
            self.highest_pop_id = self.highest_pop_id.max(id);
            self.pops.remove(&id);
            self.pop_removals.push(PopRemoval {
                id,
                why: PopExit::UnderOneHousehold,
            });
        }
    }

    /// # Unlist Merged
    ///
    /// Unlists member pop `id`, which merged into pop `into`.
    ///
    /// The removal is [`PopExit::Merged`]. A pop that is not a member is
    /// left alone. The caller drops the actor.
    pub fn unlist_merged(&mut self, id: usize, into: usize) {
        self.highest_pop_id = self.highest_pop_id.max(id);
        if self.pops.remove(&id) {
            self.pop_removals.push(PopRemoval {
                id,
                why: PopExit::Merged { into },
            });
        }
    }

    /// # Demand Gap
    ///
    /// Units a day of `good` buyers want and do not get: the gap founders,
    /// firms and pops weigh a new line by.
    ///
    /// The larger of the smoothed unmet demand, what was sought past what was
    /// offered today, the units priced-out buyers still wanted today, see
    /// [`DealGood::priced_out`], and the units the live firms sought and did
    /// not get, [`MarketGood::firm_gap`]. These measure the same missing
    /// units from different sides, so the largest stands for them. On top
    /// comes `want_weight`, `firm.select_want_weight`, of the want buyers
    /// could not pay for past the unmet demand, [`MarketGood::want_gap`], so a
    /// bid a purse caps still hints at demand. A good with no row has no
    /// gap. Returns that, at least 0.
    pub fn demand_gap(&self, good: usize, want_weight: f64) -> f64 {
        let Some(row) = self.goods.get(&good) else {
            return 0.0;
        };
        let seen = row.unmet.max(row.sought - row.offered).max(row.deal.priced_out).max(row.firm_gap).max(0.0);
        let hinted = want_weight.max(0.0) * (row.want_gap - row.unmet).max(0.0);
        seen + hinted
    }

    /// # Expected Price
    ///
    /// The price a new seller of `good` can expect.
    ///
    /// The market price, or the mean bid of today's priced-out buyers,
    /// [`DealGood::would_pay`], when some were priced out and it is higher.
    /// Returns that.
    pub fn expected_price(&self, good: usize) -> f64 {
        let price = self.price(good);
        match self.goods.get(&good) {
            Some(row) if row.deal.priced_out > 0.0 => row.deal.would_pay.map_or(price, |bid| price.max(bid)),
            _ => price,
        }
    }

    /// # Record Supply
    ///
    /// Adds `amount` to the market's supply of `good_id`.
    pub(crate) fn record_supply(&mut self, good_id: usize, amount: f64) {
        let row = self
            .goods
            .entry(good_id)
            .or_insert(MarketGood::new());
        row.stock += amount;
    }
}

/// What deal settling reads of a producer beside its book.
pub(crate) struct Producer {
    /// The processes of its lines.
    pub(crate) processes: Vec<usize>,
    /// Inputs it is chronically short of, see [`Firm::chronic`]. A pop has
    /// none.
    pub(crate) chronic: HashSet<usize>,
    /// Its aggression, from -1 to 1, which leans its margin.
    pub(crate) aggression: f64,
    /// Whether it could not fund a run today and sells its stock off with
    /// whole cuts.
    pub(crate) fire_sale: bool,
    /// The internal price of one unit of time for each of its processes, see
    /// [`Pop::time_price`], priced without that process's own line. A firm
    /// holds no time and has none, so its time costs nothing.
    pub(crate) time_price: HashMap<usize, f64>,
    /// Units a pop's labor process makes per unit of time, see
    /// [`Pop::labor_yield`], by process. [`break_even`] spreads a labor
    /// run's cost over this many units a unit of time, not the recipe's
    /// static output. A firm and a pop's other lines have none.
    pub(crate) labor_yield: HashMap<usize, f64>,
    /// How much harder it raises a short input bid from coin over its
    /// reserve, see [`deal::reserve_boost`]. 1 is no boost, and a pop has
    /// none.
    pub(crate) reserve_boost: f64,
}

impl Producer {
    /// # Time Price For
    ///
    /// The internal price of one unit of time on process `process`. Returns
    /// it from [`Self::time_price`], or 0 for a process it has none for.
    fn time_price_for(&self, process: usize) -> f64 {
        self.time_price.get(&process).copied().unwrap_or(0.0)
    }
}

/// # Producer Of
///
/// What deal settling reads of `actor` beside its book.
///
/// A pop gives the processes of its job's lines, its aggression and, for
/// each line, the internal price of its time without that line, see
/// [`Pop::time_price`] on `market` with `factuals`. A firm gives its lines'
/// processes, the inputs it is chronically short of, see [`Firm::chronic`],
/// its aggression, and whether it is starving, see [`Firm::starve_days`], no
/// time price, and its
/// [`deal::reserve_boost`] from its coin, [`crate::game::pop::firm_purse`],
/// over [`Firm::reserve_target`]. `pop_at` and
/// `firm_at` find the actor in `pops` and `firms`. Returns that, or `None`
/// for an actor in neither.
pub(crate) fn producer_of(
    pops: &[Pop], firms: &[Firm], pop_at: &HashMap<usize, usize>, firm_at: &HashMap<usize, usize>, actor: Actor,
    market: &Market, factuals: &Factuals,
) -> Option<Producer> {
    match actor {
        Actor::Pop(id) => pop_at.get(&id).map(|&at| {
            let pop = &pops[at];
            Producer {
                processes: pop.job.lines.iter().map(|line| line.process).collect(),
                chronic: HashSet::default(),
                aggression: pop.personality.aggression,
                fire_sale: false,
                time_price: pop
                    .job
                    .lines
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(at, line)| (line.process, pop.ask_time_price(at, factuals, Some(market))))
                    .collect(),
                labor_yield: pop
                    .job
                    .lines
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, line)| factuals.get_process(line.process).is_some_and(|process| process.is_labor()))
                    .map(|(at, line)| (line.process, pop.labor_yield(at)))
                    .collect(),
                reserve_boost: 1.0,
            }
        }),
        Actor::Firm(id) => firm_at.get(&id).map(|&at| {
            let firm = &firms[at];
            Producer {
                processes: firm.production_lines().map(|line| line.process).collect(),
                chronic: firm.chronic_inputs(),
                aggression: firm.personality.aggression,
                fire_sale: firm.starve_days > 0,
                time_price: HashMap::default(),
                labor_yield: HashMap::default(),
                reserve_boost: deal::reserve_boost(
                    crate::game::pop::firm_purse(firm, market, factuals),
                    firm.reserve_target,
                    factuals.config.deal.reserve_bid_rate,
                    factuals.config.deal.reserve_bid_max,
                ),
            }
        }),
        _ => None,
    }
}

/// # Deal Book
///
/// The deal book of `actor`, found in `pops` or `firms` through `pop_at`
/// and `firm_at`. Returns it, or `None` for an actor in neither.
pub(crate) fn deal_book<'a>(
    pops: &'a mut [Pop], firms: &'a mut [Firm], pop_at: &HashMap<usize, usize>, firm_at: &HashMap<usize, usize>,
    actor: Actor,
) -> Option<&'a mut deal::DealBook> {
    match actor {
        Actor::Pop(id) => pop_at.get(&id).map(|&at| &mut pops[at].deal),
        Actor::Firm(id) => firm_at.get(&id).map(|&at| &mut firms[at].deal),
        _ => None,
    }
}

/// # Run Cost
///
/// What one run of `process` costs a producer at its own realized prices,
/// before wages.
///
/// Each required input used up, destroyed or consumed, costs its amount at
/// the recent price `book` paid for it, [`deal::DealBook::paid_price`], or
/// the `market` price for a good it has not bought. Capital costs its
/// amount at that price times its wear a run, see [`deal::wear_rate`], at
/// least `deal.min_wear`. Required time costs its amount at `time_price`,
/// the producer's internal price of time, see [`Producer::time_price_for`],
/// which is 0 for a firm. Factors, optional inputs and the slot that takes
/// `skip` are left out. A bucket slot costs its current good, see
/// [`crate::game::process::ProcessInput::good`]. `factuals` supplies the
/// goods. Returns that cost.
fn run_cost(
    process: &Process, skip: Option<usize>, book: &deal::DealBook, market: &Market, factuals: &Factuals, time_price: f64,
) -> f64 {
    let min_wear = factuals.config.deal.min_wear;
    process
        .inputs
        .iter()
        .filter(|input| !input.is_optional() && !skip.is_some_and(|good| input.holds_good(good)))
        .map(|input| {
            if input.good == TIME {
                return input.amount * time_price.max(0.0);
            }
            let price = book.paid_price.get(&input.good).copied().unwrap_or_else(|| market.price(input.good));
            match input.input_type {
                InputType::Destroyed | InputType::Consumed => input.amount * price,
                InputType::Capital => {
                    let decay = factuals.get_good(input.good).map_or(0.0, |spec| spec.working_decay());
                    input.amount * price * deal::wear_rate(decay, min_wear)
                }
                InputType::Factor => 0.0,
            }
        })
        .sum()
}

/// # Break Even
///
/// What one unit of `good` costs `producer` to make by its own recipes, at
/// its own realized prices.
///
/// For each of its processes that puts out `good`, the cost is
/// [`run_cost`] over the units of `good` a run makes, with the time the run
/// takes at the producer's time price for that process. The owner wage is
/// left out: it is paid out of margin, capped by it, see
/// [`Firm::wage_cap`], so counting it as a cost too would charge it twice.
/// `book` holds its recent
/// paid prices and `market` prices the goods it has not bought. A pop's
/// labor line that spends only time costs that time, so its break-even is
/// the time a unit takes times the pop's time price. A pop's labor process
/// spreads that cost over the units its line makes per unit of time, see
/// [`Producer::labor_yield`] and [`Pop::labor_yield`], times the run's
/// time, not over the recipe's static output: the price is per unit of
/// time, so dividing by a static 0.75 charged an unskilled unit a third
/// over its time and a skilled one several times over. The pop's time
/// price for the line is [`Pop::ask_time_price`]. Returns the lowest such
/// cost, or `None` when no line makes the good or the cost is not above 0,
/// as for a labor line of a pop whose time has no other use.
pub(crate) fn break_even(producer: &Producer, good: usize, book: &deal::DealBook, market: &Market, factuals: &Factuals) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &id in &producer.processes {
        let Some(process) = factuals.get_process(id) else {
            continue;
        };
        let made: f64 = process.outputs.iter().filter(|row| row.good == good).map(|row| row.amount).sum();
        if made <= 0.0 {
            continue;
        }
        let first = process.outputs.first().is_some_and(|row| row.good == good);
        let made = match producer.labor_yield.get(&id) {
            Some(&rate) if first && process.is_labor() && process.work_time(factuals) > 0.0 => rate * process.work_time(factuals),
            _ => made,
        };
        let time_price = producer.time_price_for(id);
        let unit = run_cost(process, None, book, market, factuals, time_price) / made;
        best = Some(best.map_or(unit, |low: f64| low.min(unit)));
    }
    best.filter(|cost| cost.is_finite() && *cost > 1e-12)
}

/// # Durable Input
///
/// Whether `good` is a capital or factor input, required or optional, of
/// any of `producer`'s processes, any member of a bucket slot included. `factuals` supplies the processes.
/// Returns that.
pub(crate) fn durable_input(producer: &Producer, good: usize, factuals: &Factuals) -> bool {
    producer.processes.iter().filter_map(|&id| factuals.get_process(id)).any(|process| {
        process.inputs.iter().any(|input| {
            input.holds_good(good) && matches!(input.input_type, InputType::Capital | InputType::Factor)
        })
    })
}

/// # Input Ceiling
///
/// The most `producer`'s output leaves to pay for one unit of input `good`:
/// the soft ceiling on its bid.
///
/// For each of its processes that needs `good` as a required input, any
/// member of a bucket slot included, priced at its own wear, a run's
/// revenue is each output's amount at the recent price `book` sold it at,
/// [`deal::DealBook::sale_price`], or the `market` price for one it has not
/// sold. Off that come the other inputs, [`run_cost`] without `good` and
/// with the run's time at the producer's time price. The owner wage is paid
/// out of margin and is not taken off here. What is left is split over
/// the input's amount, or for capital over its amount times its wear a run,
/// see [`deal::wear_rate`]. An optional capital input is worth what its
/// effects add to a run instead, the margin with it over the margin without
/// it at market prices, with the slot's effects scaled by the efficiency of
/// `good`, see [`crate::game::pop::optional_gain`], split the
/// same way over its wear. So a capital input's ceiling is the margin it
/// enables over its working life, the runs one unit lasts. Time and factors
/// have no ceiling. `factuals`
/// supplies the processes and goods. Returns the highest such ceiling, which
/// can be 0 or less, or `None` when no line needs the good.
pub(crate) fn input_ceiling(producer: &Producer, good: usize, book: &deal::DealBook, market: &Market, factuals: &Factuals) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &id in &producer.processes {
        let Some(process) = factuals.get_process(id) else {
            continue;
        };
        let Some(input) = process.inputs.iter().find(|input| {
            input.holds_good(good)
                && good != TIME
                && (!input.is_optional() || matches!(input.input_type, InputType::Capital))
                && input.amount > 0.0
                && !matches!(input.input_type, InputType::Factor)
        }) else {
            continue;
        };
        if input.is_optional() {
            let decay = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
            let units = input.amount * deal::wear_rate(decay, factuals.config.deal.min_wear);
            let ceiling = crate::game::pop::optional_gain(process, input, good, Some(market)) / units;
            best = Some(best.map_or(ceiling, |high: f64| high.max(ceiling)));
            continue;
        }
        let revenue: f64 = process
            .outputs
            .iter()
            .map(|row| row.amount * book.sale_price.get(&row.good).copied().unwrap_or_else(|| market.price(row.good)))
            .sum();
        let time_price = producer.time_price_for(id);
        let left = revenue - run_cost(process, Some(good), book, market, factuals, time_price);
        let units = match input.input_type {
            InputType::Capital => {
                let decay = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
                input.amount * deal::wear_rate(decay, factuals.config.deal.min_wear)
            }
            _ => input.amount,
        };
        let ceiling = left / units;
        best = Some(best.map_or(ceiling, |high: f64| high.max(ceiling)));
    }
    best
}

/// # Tender Value
///
/// The value of the tender `firm` holds.
///
/// `tender` is each currency and its price, from
/// [`Market::payment_tender`]. Each currency's quantity on the firm, 0 when
/// it holds none, times its price. Returns the sum.
pub(crate) fn tender_value(firm: &Firm, tender: &[(usize, f64)]) -> f64 {
    tender
        .iter()
        .map(|(good, price)| firm.property.get(good).map_or(0.0, |row| row.quantity) * price)
        .sum()
}

/// # Firm Profit
///
/// What `firm` earned on the day its budget closed.
///
/// Sold value less input cost, rot, depreciation, and the owner wage, from
/// [`Firm::budget`]. A loss is 0. Returns that profit.
pub(crate) fn firm_profit(firm: &Firm) -> f64 {
    let budget = &firm.budget;
    (budget.sold_value + budget.dividend_income - budget.input_cost - budget.rot_cost - budget.depreciation - budget.wage)
        .max(0.0)
}

/// # Pay Tender
///
/// Pays up to `bill` abstract value from `firm` to `pop`.
///
/// `tender` is each good and its price, least durable first. A take is
/// truncated with [`grid_down`] to [`CURRENCY_STEP`] and not above the
/// units on hand. A bill that truncates to 0 pays nothing. The units
/// leave the firm, are added to the pop, and are added to `paid` by good.
/// The unpaid part of `bill` is not carried past this call. Returns the
/// abstract value that left.

/// # Coin Total
///
/// The value of all the tender `pops` and `firms` hold.
///
/// `tender` is each currency and its price, from
/// [`Market::payment_tender`]. Dead firms count, since their coin is still
/// on the market until they are wound up. Returns that sum.
pub(crate) fn coin_total(pops: &[Pop], firms: &[Firm], tender: &[(usize, f64)]) -> f64 {
    let in_pops: f64 = pops
        .iter()
        .map(|pop| {
            tender
                .iter()
                .map(|(good, price)| pop.property.get(good).map_or(0.0, |row| row.quantity) * price)
                .sum::<f64>()
        })
        .sum();
    let in_firms: f64 = firms.iter().map(|firm| tender_value(firm, tender)).sum();
    in_pops + in_firms
}

/// # Planned Runs
///
/// Each of `firm`'s lines with the runs a day of its plan asks for.
///
/// A line's runs are its target, or what it attempted when it has none,
/// and the first line runs at least `floor`. `factuals` supplies the
/// processes, and a line whose process is missing is left out. Returns
/// each line's process and runs.
fn planned_runs<'a>(firm: &Firm, factuals: &'a Factuals, floor: f64) -> Vec<(&'a Process, f64)> {
    firm.production_lines()
        .enumerate()
        .filter_map(|(at, line)| {
            let process = factuals.get_process(line.process)?;
            let mut runs = line.target.unwrap_or(line.attempted).max(0.0);
            if at == 0 {
                runs = runs.max(floor);
            }
            Some((process, runs))
        })
        .collect()
}

/// # Own Price
///
/// What one unit of `good` costs `firm` by its own quotes.
///
/// The higher of its recent paid price,
/// [`deal::DealBook::paid_price`], and its standing bid,
/// [`deal::DealBook::bid_abs`], so a firm raising its bid to find a good it
/// is short of holds coin for that bid. A good it has neither for takes the
/// `market` price. Returns that price.
fn own_price(firm: &Firm, market: &Market, good: usize) -> f64 {
    let book = &firm.deal;
    match (book.paid_price.get(&good), book.bid_abs.get(&good)) {
        (None, None) => market.price(good),
        (paid, bid) => paid.copied().unwrap_or(0.0).max(bid.copied().unwrap_or(0.0)),
    }
}

/// # Reserve Day Cost
///
/// What a day of `firm`'s planned runs costs it at its own prices.
///
/// The runs are [`planned_runs`] with `floor`. Each required input a run
/// destroys or consumes costs its amount at [`own_price`], and capital its
/// amount at that price times its wear a run, see [`deal::wear_rate`], at
/// least `deal.min_wear`. Time, factors and optional inputs cost nothing,
/// as in [`run_cost`] for a firm. A price spike on a good the firm neither
/// buys nor bids for does not size it. The units its own lines make for
/// each other, see [`Firm::own_supply`], are not bought, so they come off
/// at the same prices. `factuals` supplies the processes and goods.
/// Returns that cost, at least 0.
pub(crate) fn reserve_day_cost(firm: &Firm, factuals: &Factuals, market: &Market, floor: f64) -> f64 {
    let min_wear = factuals.config.deal.min_wear;
    let mut cost = 0.0;
    for (process, runs) in planned_runs(firm, factuals, floor) {
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
                continue;
            }
            let price = own_price(firm, market, input.good);
            cost += runs * match input.input_type {
                InputType::Destroyed | InputType::Consumed => input.amount * price,
                InputType::Capital => {
                    let decay = factuals.get_good(input.good).map_or(0.0, |spec| spec.working_decay());
                    input.amount * price * deal::wear_rate(decay, min_wear)
                }
                InputType::Factor => 0.0,
            };
        }
    }
    let own: f64 = firm.own_supply(factuals).iter().map(|(&good, &units)| units * own_price(firm, market, good)).sum();
    (cost - own).max(0.0)
}

/// # Capital Gap Cost
///
/// The coin `firm` needs to buy the capital its planned runs lack.
///
/// The runs are [`planned_runs`] with `floor`. Each required
/// [`InputType::Capital`] input needs its amount a run, summed over the
/// lines by good, and a required [`InputType::Factor`] needs its amount
/// once. What the firm holds comes off, and the units still missing are
/// priced at [`own_price`]. A good that is not for sale adds nothing.
/// Returns the sum.
pub(crate) fn capital_gap_cost(firm: &Firm, factuals: &Factuals, market: &Market, floor: f64) -> f64 {
    let mut need: HashMap<usize, f64> = HashMap::default();
    for (process, runs) in planned_runs(firm, factuals, floor) {
        if runs <= 0.0 {
            continue;
        }
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
                continue;
            }
            match input.input_type {
                InputType::Capital => *need.entry(input.good).or_insert(0.0) += runs * input.amount,
                InputType::Factor => {
                    let row = need.entry(input.good).or_insert(0.0);
                    *row = row.max(input.amount);
                }
                _ => {}
            }
        }
    }
    need.into_iter()
        .filter(|(good, _)| factuals.is_for_sale(*good))
        .map(|(good, units)| {
            let gap = (units - firm.holding(good)).max(0.0);
            gap * own_price(firm, market, good)
        })
        .sum()
}

/// # Buffer Reserve
///
/// The coin a firm keeps back before it pays out its excess, without its
/// held starting capital.
///
/// `want` is the buffer the firm's costs ask for, its buffer days of
/// running cost plus the capital its runs lack. `cap` is its share of the
/// coin on the market, `firm.reserve_coin_share` of all coin over the live
/// firms, and `floor` is `firm.reserve_floor_days` of its realized running
/// cost. The want is held to the cap, the floor then lifts it back up to
/// what the firm actually spends, and the result is never below 0. Returns
/// that buffer.
pub(crate) fn buffer_reserve(want: f64, cap: f64, floor: f64) -> f64 {
    want.min(cap).max(floor).max(0.0)
}

/// # Excess Share
///
/// The share of its excess coin a firm pays out today by the share rule.
///
/// `ratio` is its purse over what it keeps, and `days_over` the days in a row
/// that ratio was over `firm.excess_over_ratio`, see
/// [`crate::game::firm::Firm::days_over`]. The share is
/// `firm.excess_share_base` plus `firm.excess_share_ratio` times the ratio
/// less 1, plus `firm.excess_share_day` for each day over up to
/// `firm.excess_share_days_max`, held from the base to
/// `firm.excess_share_max`. So a purse far over what it keeps, or one that
/// stays over, pays out faster. Returns that share.
pub(crate) fn excess_share(ratio: f64, days_over: u32, config: &crate::game::config::FirmConfig) -> f64 {
    let base = config.excess_share_base.clamp(0.0, 1.0);
    let top = config.excess_share_max.clamp(base, 1.0);
    let days = days_over.min(config.excess_share_days_max) as f64;
    let raw = base + config.excess_share_ratio.max(0.0) * (ratio - 1.0) + config.excess_share_day.max(0.0) * days;
    if raw.is_nan() {
        return base;
    }
    raw.clamp(base, top)
}

/// # Excess Payout
///
/// The excess dividend a firm pays its owners today.
///
/// `purse` is its tender, `kept` the coin it keeps back, its held starting
/// capital, buffer and kept funds. `margin` is its recent realized margin a
/// day, sales less inputs, rot and wear, see
/// [`crate::game::firm::Firm::average_margin`], and `None` when it keeps
/// none. `multiple` is `firm.excess_profit_multiple`, `share` the day's
/// excess share, see [`excess_share`], and `smooth` its average dividend a
/// day, see [`crate::game::firm::Firm::average_dividend`].
///
/// The excess is the purse over what is kept, at least 0. Today pays the
/// largest of `multiple` times the margin, a margin of 0 or less or none
/// paying nothing this way, `share` of the excess, and `smooth`, so a firm
/// that has been paying keeps paying on a slow day, and never more than the
/// excess. Returns that payout.
pub(crate) fn excess_payout(purse: f64, kept: f64, margin: Option<f64>, multiple: f64, share: f64, smooth: f64) -> f64 {
    let excess = (purse - kept).max(0.0);
    let profit_cap = multiple.max(0.0) * margin.unwrap_or(0.0).max(0.0);
    excess.min(profit_cap.max(share.clamp(0.0, 1.0) * excess).max(smooth.max(0.0)))
}

/// # Pressure Factor
///
/// The factor a good's shortage pressure puts on selection scores.
///
/// One plus `pressure` over `market.pressure_score_scale`, at most
/// `market.pressure_score_max` and at least 1. `config` is the market
/// config. Returns that factor.
pub(crate) fn pressure_factor(pressure: f64, config: &crate::game::config::MarketConfig) -> f64 {
    let scale = config.pressure_score_scale.max(1e-9);
    (1.0 + pressure.max(0.0) / scale).min(config.pressure_score_max.max(1.0)).max(1.0)
}

/// One candidate's terms for [`selection_scores`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct SelectTerms {
    /// Expected profit a day, revenue less spend.
    pub profit: f64,
    /// Spend a day: inputs, wear, labor at least at the pops' time price, and
    /// any wage.
    pub spend: f64,
    /// The output's salability, from 0 to 1.
    pub salability: f64,
    /// The output's gap in runs: its gap over one run's output.
    pub gap_runs: f64,
    /// The output's pressure factor, see [`pressure_factor`].
    pub pressure: f64,
}

/// # Selection Scores
///
/// Scores each of `terms` for a weighted draw: founding, a firm's new
/// line, an owner split and a pop's craft choice.
///
/// Only a candidate with a positive profit is scored; any other scores 0.
/// Its profit and its return on cost, profit over spend, are each taken over
/// the median of the scored candidates and held to `cap`, so no one outlier
/// takes the draw. The score is the square root of those two times one plus
/// salability, times one plus the gap in runs held to `gap_max`, times the
/// pressure factor. The draw weighs each score squared, see
/// [`selection_weight`]. Returns the scores in `terms`'s order.
pub(crate) fn selection_scores(terms: &[SelectTerms], cap: f64, gap_max: f64) -> Vec<f64> {
    let roc = |row: &SelectTerms| row.profit / row.spend.max(row.profit * 1e-3).max(1e-9);
    let positive: Vec<&SelectTerms> = terms.iter().filter(|row| row.profit.is_finite() && row.profit > 0.0).collect();
    if positive.is_empty() {
        return vec![0.0; terms.len()];
    }
    let median = |mut values: Vec<f64>| -> f64 {
        values.sort_by(|a, b| a.total_cmp(b));
        let mid = values.len() / 2;
        let middle = if values.len() % 2 == 0 { (values[mid - 1] + values[mid]) / 2.0 } else { values[mid] };
        middle.max(1e-12)
    };
    let mid_profit = median(positive.iter().map(|row| row.profit).collect());
    let mid_roc = median(positive.iter().map(|row| roc(row)).collect());
    let cap = cap.max(1.0);
    terms
        .iter()
        .map(|row| {
            if !(row.profit.is_finite() && row.profit > 0.0) {
                return 0.0;
            }
            let profit = (row.profit / mid_profit).min(cap);
            let ret = (roc(row) / mid_roc).min(cap);
            let gap = row.gap_runs.max(0.0).min(gap_max.max(0.0));
            (profit * ret).sqrt() * (1.0 + row.salability.clamp(0.0, 1.0)) * (1.0 + gap) * row.pressure.max(1.0)
        })
        .collect()
}

/// # Selection Weight
///
/// The draw weight of a selection score: its square, so the better
/// candidates take most draws while every positive one keeps a chance.
/// Returns that weight.
pub(crate) fn selection_weight(score: f64) -> f64 {
    if score.is_finite() && score > 0.0 { score * score } else { 0.0 }
}

/// # Lag Buffer
///
/// The excess buffer's cost, stepped toward `current`.
///
/// A rise is taken in full, so dearer inputs raise the reserve at once. A
/// fall closes a tenth of the gap, so a cut in iterations barely releases
/// the reserve. Returns that cost.
pub(crate) fn lag_buffer(buffer: f64, current: f64) -> f64 {
    if current >= buffer {
        current
    } else {
        buffer - 0.1 * (buffer - current)
    }
}

/// # Scale Registry Bill
///
/// Scales one payout bill by a Share Registry's payout `scale` and adds the
/// withheld part to `withheld`. `round` applies coin rounding, as dividends
/// do. At a scale of 1 the bill is unchanged. Returns the bill to pay.
pub(crate) fn scale_registry_bill(bill: f64, scale: f64, round: bool, withheld: &mut f64) -> f64 {
    let finish = |v: f64| if round { crate::game::share::round_coin(v) } else { v };
    let full = finish(bill);
    if scale >= 1.0 || !(bill.is_finite() && bill > 0.0) {
        return full;
    }
    let scaled = finish(bill * scale.max(0.0));
    *withheld += (full - scaled).max(0.0);
    scaled
}

pub(crate) fn pay_tender(
    firm: &mut Firm, pop: &mut Pop, tender: &[(usize, f64)], bill: f64,
    paid_units: &mut HashMap<usize, f64>,
) -> f64 {
    if !(bill.is_finite() && bill > 0.0) {
        return 0.0;
    }
    let mut owed = bill;
    let mut paid = 0.0;
    for (good, price) in tender {
        if owed <= 1e-9 {
            break;
        }
        if !(price.is_finite() && *price > 0.0) {
            continue;
        }
        let open = firm
            .property
            .get(good)
            .map(|row| row.quantity)
            .unwrap_or(0.0);
        let units = grid_down((owed / price).min(open), CURRENCY_STEP);
        if units <= 0.0 {
            continue;
        }
        let taken = firm.release_good(*good, units);
        if taken <= 0.0 {
            continue;
        }
        pop.receive_payment(*good, taken);
        *paid_units.entry(*good).or_insert(0.0) += taken;
        let value = taken * price;
        owed -= value;
        paid += value;
    }
    paid
}

/// Pays up to `bill` abstract value in tender goods from `from` firm to `to` firm.
pub(crate) fn pay_tender_to_firm(
    from: &mut Firm, to: &mut Firm, tender: &[(usize, f64)], bill: f64,
    paid_units: &mut HashMap<usize, f64>,
) -> f64 {
    if !(bill.is_finite() && bill > 0.0) {
        return 0.0;
    }
    let mut owed = bill;
    let mut paid = 0.0;
    for (good, price) in tender {
        if owed <= 1e-9 {
            break;
        }
        if !(price.is_finite() && *price > 0.0) {
            continue;
        }
        let open = from
            .property
            .get(good)
            .map(|row| row.quantity)
            .unwrap_or(0.0);
        let units = grid_down((owed / price).min(open), CURRENCY_STEP);
        if units <= 0.0 {
            continue;
        }
        let taken = from.release_good(*good, units);
        if taken <= 0.0 {
            continue;
        }
        to.receive_good(*good, taken);
        *paid_units.entry(*good).or_insert(0.0) += taken;
        let value = taken * price;
        owed -= value;
        paid += value;
    }
    paid
}

/// # Pay Owner Bill
///
/// Pays up to [bill] from firms[[firm_at]] to [payee], drawing from the payer's
/// primary checking account first and from its cash for the remainder.
/// [shielded] applies the bank reserve shield of owner wages and profit
/// dividends: only cash above that shield may leave the payer's own coin.
/// Records paid units by good in [paid_units]. Returns the abstract value paid.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pay_owner_bill(
    market: &Market, pops: &mut [Pop], firms: &mut [Firm], firm_at: usize, payee: Actor,
    tender: &[(usize, f64)], mut bill: f64, paid_units: &mut HashMap<usize, f64>, shielded: bool,
) -> f64 {
    use crate::game::econ_module::checking_pay::{checking_spendable, pay_checking_portion, SliceBooks};

    // Keep the host bank's depositor reserves out of shielded payouts.
    let free = if shielded {
        let coin = market.principal().unwrap_or(0);
        let cash = firms[firm_at].holding(coin);
        let shield = firms[firm_at].bank().map(|b| b.reserve_need(cash)).unwrap_or(0.0)
            + firms[firm_at].checking_bank().map(|cb| cb.reserve_need(cash)).unwrap_or(0.0);
        (cash - shield).max(0.0)
    } else {
        f64::INFINITY
    };

    let payer = Actor::Firm(firms[firm_at].get_id());
    let mut checking_value = 0.0;
    if firms[firm_at].checking_bank_account().is_some() && bill.is_finite() && bill > 0.0 {
        if let Some(coin) = market.principal() {
            if let Some(&(_, price)) = tender.iter().find(|(g, price)| *g == coin && price.is_finite() && *price > 0.0) {
                let mut books = SliceBooks::new(pops, firms);
                let available = checking_spendable(&books, payer, payee, bill / price, coin, false);
                if available > 0.0 {
                    let payer_id = match payer {
                        Actor::Firm(id) => id,
                        _ => firm_at,
                    };
                    let cash = crate::game::econ_module::checking_pay::CheckingBooks::get_firm(&books, payer_id)
                        .map(|firm| firm.holding(coin))
                        .unwrap_or(0.0);
                    // Round the whole coin payment as the cash tender does.
                    let limit = if shielded { bill.min(free + available * price) } else { bill };
                    let cash_limit = if shielded { cash.min(free / price) } else { cash };
                    let units = grid_down((limit / price).min(available + cash_limit.max(0.0)), CURRENCY_STEP);
                    if units > 0.0 {
                        // A partial checking payment stays on the coin grid so the
                        // cash remainder is also a whole number of coin steps.
                        let checking_units = if available + 1e-12 >= units {
                            units
                        } else {
                            grid_down(available, CURRENCY_STEP)
                        };
                        let checking_paid = pay_checking_portion(&mut books, payer, payee, coin, checking_units, false);
                        if checking_paid > 0.0 {
                            *paid_units.entry(coin).or_insert(0.0) += checking_paid;
                            checking_value = checking_paid * price;
                        }
                    }
                    if shielded {
                        bill = limit;
                    }
                }
            }
        }
    }

    let mut rest = bill - checking_value;
    if shielded {
        // Anything not covered by checking still comes only from unshielded cash.
        rest = rest.min(free);
    }
    let cash_paid = match payee {
        Actor::Pop(id) => {
            let Some(pop_at) = pops.iter().position(|p| p.get_id() == id) else { return checking_value };
            pay_tender(&mut firms[firm_at], &mut pops[pop_at], tender, rest, paid_units)
        }
        Actor::Firm(id) => {
            let Some(to_at) = firms.iter().position(|f| f.get_id() == id) else { return checking_value };
            if to_at == firm_at {
                return checking_value;
            }
            if firm_at < to_at {
                let (left, right) = firms.split_at_mut(to_at);
                pay_tender_to_firm(&mut left[firm_at], &mut right[0], tender, rest, paid_units)
            } else {
                let (left, right) = firms.split_at_mut(firm_at);
                pay_tender_to_firm(&mut right[0], &mut left[to_at], tender, rest, paid_units)
            }
        }
        _ => 0.0,
    };
    checking_value + cash_paid
}

/// # Opening Price
///
/// The first abstract value of a good that has supply or demand and no value.
///
/// `cost` is [`Market::dearest_unit_cost`], or `None` when no method charges for the
/// good. `margin` is `market.cost_margin`. A method opens at that cost times
/// `1 + margin`, and not under [`MIN_PRICE`]. No method opens at `unit`, the
/// value of one unit of time. Returns that price.
pub(crate) fn opening_price(cost: Option<f64>, unit: f64, margin: f64) -> f64 {
    match cost {
        Some(cost) => {
            debug_assert!(cost.is_finite() && cost > 0.0);
            (cost * (1.0 + margin)).max(MIN_PRICE)
        }
        None => unit,
    }
}

/// # Time Cost
///
/// The highest cost of one unit of `good`, counted in time.
///
/// `market` holds the stored values and `factuals` the processes. Each
/// process that outputs `good` costs its inputs that are not optional and
/// not factors, divided by how much of `good` one iteration makes. Time is
/// 1, times [`Process::time_scale`] for a subsistence process. A stored value is that value over [`Market::time_price`]. Any other
/// input is [`opening_price`] of its own time cost. `visiting` holds the
/// goods already being costed, and one of those is worth 1, so a loop ends.
/// A method with no cost is left out. Returns that cost, or `None` when no
/// method charges for the good.
pub(crate) fn time_cost(
    market: &Market, factuals: &Factuals, good: usize, visiting: &mut Vec<usize>,
) -> Option<f64> {
    visiting.push(good);
    let mut dearest = None;
    for process in factuals.each_process() {
        let made: f64 = process
            .outputs
            .iter()
            .filter(|row| row.good == good)
            .map(|row| row.amount)
            .sum();
        if made <= 0.0 {
            continue;
        }
        let mut cost = 0.0;
        for input in &process.inputs {
            if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                continue;
            }
            debug_assert!(input.amount.is_finite() && input.amount > 0.0);
            let worth = if input.good == TIME {
                // A subsistence process counts time in household-days.
                process.time_scale(factuals)
            } else if visiting.contains(&input.good) {
                1.0
            } else if let Some(amv) = market.stored_amv(input.good) {
                amv / market.time_price
            } else {
                opening_price(
                    time_cost(market, factuals, input.good, visiting),
                    1.0,
                    factuals.config.market.cost_margin,
                )
            };
            cost += input.amount * worth;
        }
        if cost <= 0.0 {
            continue;
        }
        let unit = cost / made;
        debug_assert!(unit.is_finite() && unit > 0.0);
        dearest = Some(dearest.map_or(unit, |best: f64| best.max(unit)));
    }
    visiting.pop();
    dearest
}

/// # Unsold Price
///
/// The next abstract value of a good that was offered and did not trade.
///
/// `price` is the abstract value before this step. `sought` and `offered`
/// are the good's own ledger, with `offered` above `sought`. `fall` is
/// `market.unsold_fall`. The value is multiplied by
/// `1 - fall * (offered - sought) / offered`, so it falls by at most `fall`.
/// Returns that value.
fn unsold_price(price: f64, sought: f64, offered: f64, fall: f64) -> f64 {
    debug_assert!(price.is_finite() && price > 0.0);
    debug_assert!(sought.is_finite() && sought >= 0.0);
    debug_assert!(offered.is_finite() && offered > sought);
    debug_assert!(fall.is_finite() && (0.0..=1.0).contains(&fall));
    price * (1.0 - fall * (offered - sought) / offered)
}

/// # Capped Rise
///
/// `next` held to the dearest cost of the good plus its margin, when it rises.
///
/// `morning` is the value before this step and `next` the traded value.
/// `cost` is [`Market::dearest_unit_cost`], or `None` when no method
/// charges for the good. `margin` is `market.cost_margin`. A rise stops at
/// that cost times `1 + margin`, or at `morning` when `morning` is already
/// above it, so a cap never lowers a price. A fall and a good with no cost
/// are left as they are. Returns that value.
/// Soft cap from the highest affordable unmet bid.
///
/// When `next` is above `bid` and nothing traded, the rise is limited to
/// `soft` of the morning price (default 1%). A fall or a price already under
/// the bid is left alone. Returns the limited value.
fn soft_bid_cap(morning: f64, next: f64, bid: f64, soft: f64) -> f64 {
    debug_assert!(morning.is_finite() && morning > 0.0);
    debug_assert!(next.is_finite());
    debug_assert!(bid.is_finite() && bid > 0.0);
    debug_assert!(soft.is_finite() && soft >= 0.0);
    if next <= morning || next <= bid {
        return next;
    }
    let limited = morning * (1.0 + soft);
    next.min(limited).max(bid)
}

fn capped_rise(morning: f64, next: f64, cost: Option<f64>, margin: f64) -> f64 {
    debug_assert!(morning.is_finite() && morning > 0.0);
    debug_assert!(next.is_finite() && next > 0.0);
    let Some(cost) = cost else {
        return next;
    };
    debug_assert!(cost.is_finite() && cost > 0.0);
    if next <= morning {
        return next;
    }
    next.min((cost * (1.0 + margin)).max(morning))
}

/// # Stability
///
/// The share of a traded price step that is kept.
///
/// `sought`, `offered` and `traded` are the good's ledger for the day.
/// What was left over is the unmet bids, `max(sought - traded, 0)`, plus
/// the unsold offers, `max(offered - traded, 0)`. The share is that over
/// `weight` times `traded`, at most 1. A day that traded nothing, or a
/// weight of 0, keeps the whole step. A good that cleared leaves little
/// over, so its price barely moves, and thin trade never moves a price
/// faster than the whole step. Returns that share.
pub(crate) fn stability(sought: f64, offered: f64, traded: f64, weight: f64) -> f64 {
    debug_assert!(sought.is_finite() && offered.is_finite() && traded.is_finite());
    let scale = weight * traded;
    if scale <= 0.0 {
        return 1.0;
    }
    let left = (sought - traded).max(0.0) + (offered - traded).max(0.0);
    (left / scale).min(1.0)
}

/// # On Tick
///
/// Puts the price `next` on the grid of `tick`.
///
/// `morning` is the price before the step. A price that rose rounds up to
/// the next multiple of `tick`, and one that fell rounds down, so any move
/// changes the price by at least one tick. A price that did not move is
/// set to the nearest multiple, which leaves one already on the grid where
/// it is. No result is under `tick`, and a `tick` of 0 or less leaves
/// `next` as it is. Returns that price.
pub(crate) fn on_tick(morning: f64, next: f64, tick: f64) -> f64 {
    if tick <= 0.0 || !next.is_finite() {
        return next;
    }
    let steps = next / tick;
    let moved = (next - morning).abs() > morning.abs() * 1e-12;
    let snapped = if !moved {
        steps.round()
    } else if next > morning {
        (steps - 1e-9).ceil()
    } else {
        (steps + 1e-9).floor()
    };
    snapped.max(1.0) * tick
}

/// # Banded Price
///
/// The next abstract value of a good whose offers split into hard and soft.
///
/// `price` is the value before this step. `sought` is what buyers bid,
/// `offered` every unit posted, and `hard` the posted units the sellers
/// needed to sell, at most `offered`. `soft_fall_share` is
/// `market.soft_fall_share`. More sought than offered rises by
/// [`traded_price`] against `offered`, with `gain` the step already scaled
/// by [`stability`]. Less sought than the hard units
/// plus that share of the soft units, `(offered - hard)`, falls by
/// [`traded_price`] against that floor. Anything between holds. Returns
/// that value.
fn banded_price(
    price: f64, sought: f64, offered: f64, hard: f64, gain: f64, cap: f64, soft_fall_share: f64,
) -> f64 {
    debug_assert!(hard.is_finite() && hard >= 0.0 && hard <= offered + 1e-9);
    debug_assert!(soft_fall_share.is_finite() && (0.0..=1.0).contains(&soft_fall_share));
    let floor = hard + soft_fall_share * (offered - hard).max(0.0);
    if sought > offered {
        traded_price(price, sought, offered, gain, cap)
    } else if sought < floor {
        traded_price(price, sought, floor, gain, cap)
    } else {
        price
    }
}

/// # Traded Price
///
/// The next abstract value of a good that traded.
///
/// `price` is the abstract value before this step. `sought` and `offered`
/// are the good's own ledger. The value is multiplied by
/// `1 + gain * clamp((sought - offered) / max(sought, offered), cap, -cap)`.
/// A ledger with both sides at 0 leaves the value where it is. Returns that
/// value.
fn traded_price(price: f64, sought: f64, offered: f64, gain: f64, cap: f64) -> f64 {
    debug_assert!(price.is_finite() && price > 0.0);
    debug_assert!(sought.is_finite() && sought >= 0.0);
    debug_assert!(offered.is_finite() && offered >= 0.0);
    let scale = sought.max(offered);
    let step = if scale == 0.0 {
        0.0
    } else {
        ((sought - offered) / scale).clamp(-cap, cap)
    };
    let next = price * (1.0 + gain * step);
    debug_assert!(next.is_finite() && next > 0.0);
    next
}

/// # Bounce Away From Zero
///
/// If `new` is inside `(-epsilon, epsilon)`, return `epsilon` with the
/// opposite sign from `old`. Otherwise return `new`.
///
/// `old` is the previous AMV. `new` is the candidate. `epsilon` is
/// [`MarketConfig::amv_epsilon`].
fn bounce_away_from_zero(old: f64, new: f64, epsilon: f64) -> f64 {
    debug_assert!(new.is_finite(), "new AMV must be finite");
    debug_assert!(epsilon > 0.0 && epsilon.is_finite(), "epsilon must be > 0");
    if new.abs() >= epsilon {
        new
    } else if old >= 0.0 {
        -epsilon
    } else {
        epsilon
    }
}

impl Default for MarketGood {
    /// # Default
    ///
    /// Salability starts at the market config default. The quantity ledgers
    /// start at 0.
    fn default() -> Self {
        Self {
            salability: MarketConfig::default().salability_default,
            stock: 0.0,
            decayed: 0.0,
            volume: 0.0,
            availability: 0.0,
            offered: 0.0,
            raw_offered: 0.0,
            pop_offered: 0.0,
            firm_offered: 0.0,
            sought: 0.0,
            pop_sought: 0.0,
            firm_sought: 0.0,
            wanted: 0.0,
            pop_bought: 0.0,
            firm_bought: 0.0,
            pop_sold: 0.0,
            firm_sold: 0.0,
            production: 0.0,
            pop_production: 0.0,
            firm_production: 0.0,
            consumption: 0.0,
            pop_consumption: 0.0,
            firm_consumption: 0.0,
            pop_decayed: 0.0,
            firm_decayed: 0.0,
            paid: 0.0,
            subsisted: 0.0,
            eaten: 0.0,
            short_days: 0,
            trade_days: 0,
            cap_lift: 0.0,
            unmet: 0.0,
            makers: 0,
            sought_avg: 0.0,
            want_gap: 0.0,
            shortage_pressure: 0.0,
            chronic_firms: 0,
            firm_gap: 0.0,
            price_trend: 0.0,
            recent_price: 0.0,
            soft_offered: 0.0,
            deal: crate::game::deal::DealGood::default(),
        }
    }
}

impl MarketGood {
    /// # New
    ///
    /// Same value as [`Self::default`].
    pub fn new() -> Self {
        Self::default()
    }
    
    /// # With Salability
    ///
    /// Stores `salability` on this good. Returns the good.
    pub fn with_salability(mut self, salability: f64) -> Self {
        self.salability = salability;
        self
    }

    /// # Is Active
    ///
    /// Whether this good traded, or had posted supply or demand, today.
    ///
    /// Returns whether volume, units offered, or units sought is above 0.
    pub fn is_active(&self) -> bool {
        self.volume > 0.0 || self.offered > 0.0 || self.sought > 0.0
    }

    /// # Set Production
    ///
    /// Stores `production` on this good.
    ///
    /// `production` must be `>= 0`.
    pub fn set_production(&mut self, production: f64) {
        debug_assert!(production >= 0.0, "production must be >= 0");
        self.production = production;
    }

    /// # Set Consumption
    ///
    /// Stores `consumption` on this good.
    ///
    /// `consumption` must be `>= 0`.
    pub fn set_consumption(&mut self, consumption: f64) {
        debug_assert!(consumption >= 0.0, "consumption must be >= 0");
        self.consumption = consumption;
    }

    /// # Set Stock
    ///
    /// Stores `stock` on this good.
    ///
    /// `stock` must be `>= 0`.
    pub fn set_stock(&mut self, stock: f64) {
        debug_assert!(stock >= 0.0, "stock must be >= 0");
        self.stock = stock;
    }
}

