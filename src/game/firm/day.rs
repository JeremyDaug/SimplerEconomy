//! Firm day loop: market day, produce, and record keeping.
//!
//! Split from mod.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::pop::{SellOffer, Pop, ShopBook};
use crate::game::util::HashMap;
use super::{shared_needs, trend_step};
use super::row::splits_by_runs;
use rand::RngCore;

impl Firm {

    /// Apply the player's price modes to bid and ask prices.
    ///
    /// Absolute sets the price directly. Relative sets it as a percent
    /// offset from the market price. Cost sets it as a percent over the
    /// input cost per unit of output. Called before market day for
    /// controlled firms.
    pub fn apply_price_modes(&mut self, market: &Market, factuals: &Factuals) {
        let modes: Vec<(usize, super::GoodPriceModes)> = self.price_modes.iter().map(|(&g, &m)| (g, m)).collect();
        for (good, modes) in modes {
            if let Some(mode) = modes.bid {
                let price = self.mode_price(good, mode, market, factuals);
                self.deal.bid_abs.insert(good, price);
            }
            if let Some(mode) = modes.ask {
                let price = self.mode_price(good, mode, market, factuals);
                self.deal.ask_abs.insert(good, price);
            }
        }
    }

    fn mode_price(&self, good: usize, mode: super::PriceMode, market: &Market, factuals: &Factuals) -> f64 {
        let price = match mode {
            super::PriceMode::Absolute(v) => v,
            super::PriceMode::Relative(pct) => market.price(good) * (1.0 + pct / 100.0),
            super::PriceMode::Cost(pct) => self.unit_input_cost(good, market, factuals) * (1.0 + pct / 100.0),
        };
        price.max(0.001)
    }

    /// Input cost per unit of `good` this firm produces.
    fn unit_input_cost(&self, good: usize, market: &Market, factuals: &Factuals) -> f64 {
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else { continue };
            let Some(output) = process.outputs.first() else { continue };
            if output.good != good || output.amount <= 0.0 { continue }
            let per_run = self.realized_per_run(0, process, Some(market)).max(output.amount);
            let cost = self.running_cost(process, 1.0, market, factuals);
            return cost / per_run;
        }
        market.price(good)
    }


    #[allow(dead_code)]
    pub(crate) fn market_day(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        pops: &mut [Pop],
        firms_before: &mut [Firm],
        firms_after: &mut [Firm],
        rng: &mut dyn RngCore,
    ) -> ShopBook {
        let mut index = crate::game::pop::OfferIndex::default();
        self.market_day_with(market, factuals, offers, &mut index, pops, firms_before, firms_after, None, rng)
    }

    /// [`Firm::market_day`] with the day's offer index, which every shop of
    /// the day shares.
    pub(crate) fn market_day_with(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        index: &mut crate::game::pop::OfferIndex,
        pops: &mut [Pop],
        firms_before: &mut [Firm],
        firms_after: &mut [Firm],
        nation: Option<&mut crate::game::nation::Nation>,
        rng: &mut dyn RngCore,
    ) -> ShopBook {
        if self.is_dead() {
            return ShopBook::default();
        }
        if self.controlled {
            self.raise_controlled_input_bids(market, factuals);
        }
        crate::game::pop::shop_firm_with(
            self,
            firms_before,
            firms_after,
            pops,
            nation,
            market,
            factuals,
            offers,
            index,
            rng,
        )
    }

    /// # Produce
    ///
    /// Runs this firm's production lines.
    ///
    /// `factuals` supplies the processes. `market` prices the run for the
    /// budget. No market prices every good at 1. The lines run in
    /// [`Self::line_order`], so a line spends what its suppliers made the
    /// same day. A good that two or more set lines destroy or consume is
    /// split by need: each line's run is cut to its share of what is on hand
    /// when its turn comes, see [`Self::shared_share`], so 50 labor for two
    /// lines that each need 50 runs both at half. A missing process is
    /// skipped, and so is one neither this firm's tech nor `market`'s has
    /// opened, see [`crate::game::techtree::TechTree::is_process_open`].
    /// `Some(0)` does not run. `None` runs
    /// as many iterations as the required inputs on hand allow. Each line
    /// records the iterations it was asked for and the iterations it
    /// finished. A line that finished some runs moves its entry in
    /// [`Self::yields`] one `firm.demand_window_days` share of the way
    /// toward the units of its first output it made per run; the first
    /// such day sets it. Process effects are not stored. A dead firm
    /// records a run of 0 on every line. A line with a planned run count runs
    /// that count times [`Firm::management`]'s fulfillment, so a firm short of
    /// the managerial work its complexity needs runs slower, see
    /// [`crate::game::econ_module::complexity`].
    pub fn produce(&mut self, factuals: &Factuals, market: Option<&Market>) {
        if self.is_dead() {
            // Yesterday's ask would still be on the line.
            for line in self.production_lines_mut() {
                line.attempted = 0.0;
                line.completed = 0.0;
            }
            return;
        }
        let lines: Vec<(usize, Option<f64>, Vec<usize>)> = self
            .production_lines()
            .enumerate()
            .map(|(at, line)| (line.process, self.run_target(at), line.inputs.clone()))
            .collect();
        let mut need_left = shared_needs(&lines, factuals);
        // Units earlier lines made today that no line has spent yet.
        let mut own_made: HashMap<usize, f64> = HashMap::default();
        // The process that put out each good in `own_made`.
        let mut makers: HashMap<usize, usize> = HashMap::default();
        self.line_books.clear();
        for index in self.line_order(factuals) {
            let (process_id, target, optional) = lines[index].clone();
            let Some(process) = factuals.get_process(process_id) else {
                self.record_run(index, 0.0, 0.0);
                continue;
            };
            // A process neither this firm nor its market has unlocked does not run.
            let mut holders = vec![&self.tech];
            holders.extend(market.map(|market| &market.tech));
            if !factuals.tech_tree.is_process_open(process, &holders) {
                self.record_run(index, 0.0, 0.0);
                continue;
            }
            // The ask is measured before the run spends inputs.
            let attempted = self.planned_iterations(process, target);
            let run_target = match target {
                Some(n) => {
                    debug_assert!(n.is_finite() && n >= 0.0);
                    if n == 0.0 {
                        self.record_run(index, 0.0, 0.0);
                        continue;
                    }
                    Some(n)
                }
                None => None,
            };
            // A line that shares a good with later lines takes only its
            // share of what is on hand, so short goods slow every line
            // that spends them alike.
            let run_target = match run_target {
                Some(n) => {
                    let share = self.shared_share(process, &need_left);
                    for input in process.inputs.iter().filter(|input| splits_by_runs(input)) {
                        if let Some(left) = need_left.get_mut(&input.good) {
                            *left = (*left - n * input.amount).max(0.0);
                        }
                    }
                    // A firm short of the managerial work its
                    // complexity needs runs every line slower, see
                    // [`Self::management`].
                    let share = share * self.management.fulfillment;
                    if n * share <= 1e-12 {
                        self.record_run(index, attempted, 0.0);
                        continue;
                    }
                    Some(n * share)
                }
                None => None,
            };
            let inputs = self.line_inputs(process, &optional);
            let mut result = process.do_process(&inputs, run_target, factuals);
            // Apply category yield bonuses from known tech features.
            let bonus = factuals.tech_tree.category_yield_bonus(&process.categories, &holders);
            if (bonus - 1.0).abs() > 1e-9 {
                for change in result.changes.values_mut() {
                    if *change > 0.0 {
                        *change *= bonus;
                    }
                }
            }
            self.apply_result(&result);
            let book = self.note_run(&result, market, &mut own_made, process_id, &mut makers);
            let entry = self.line_books.entry(process_id).or_default();
            entry.made_value += book.made_value;
            entry.bought += book.bought;
            self.record_run(index, attempted, result.iterations);
            if let Some(output) = process.outputs.first() {
                if result.iterations > 1e-9 {
                    let made = result.changes.get(&output.good).copied().unwrap_or(0.0).max(0.0)
                        / result.iterations;
                    let window = factuals.config.firm.demand_window_days.max(1.0);
                    let entry = self.yields.entry(index).or_insert(made);
                    *entry += (made - *entry) / window;
                }
            }
        }
    }

    /// # Record Keeping
    ///
    /// Clears this firm's day counters.
    ///
    /// `factuals` supplies `firm.demand_window_days` and
    /// `firm.growth_window_days`. Today's `sold` moves `sold_avg` one
    /// demand window's share of the way toward it, and `sold_trend` one
    /// growth window's share. Today's `produced` moves `made_trend` the same
    /// way. The first day sets each to today's value. `produced` is copied
    /// to `made`. Then `produced`,
    /// `consumed`, `spent`, `lost`, `reserve`, and `fresh` return to 0.
    /// `sold` stays. Quantity stays. The budget stays. Each good the firm's
    /// lines put out adds a day to [`Self::quiet_days`] when the firm made
    /// and sold none of it today, and starts over at 0 otherwise. A good no
    /// line puts out leaves the count. What the new lines, see
    /// [`Self::is_new_line`] under `firm.line_ramp_days`, bought today comes
    /// off [`Self::line_fund`], to at least 0, and the fund is cleared when
    /// no line is new.
    pub fn record_keeping(&mut self, factuals: &Factuals) {
        self.note_input_gap(factuals.config.firm.demand_window_days);
        if self.line_fund > 0.0 {
            let ramp = factuals.config.firm.line_ramp_days;
            let new: Vec<usize> = self
                .production_lines()
                .skip(1)
                .filter(|line| self.is_new_line(line.process, ramp))
                .map(|line| line.process)
                .collect();
            let bought: f64 = new.iter().map(|process| self.line_books.get(process).map_or(0.0, |book| book.bought)).sum();
            self.line_fund = if new.is_empty() { 0.0 } else { (self.line_fund - bought).max(0.0) };
        }
        let outputs = self.produced_goods(factuals);
        self.quiet_days.retain(|good, _| outputs.contains(good));
        for good in outputs {
            let active = self
                .property
                .get(&good)
                .is_some_and(|row| row.produced > 1e-9 || row.sold > 1e-9);
            let days = self.quiet_days.entry(good).or_insert(0);
            *days = if active { 0 } else { days.saturating_add(1) };
        }
        let window = factuals.config.firm.demand_window_days;
        let growth = factuals.config.firm.growth_window_days;
        let mut reserved = 0.0;
        let mut total = 0.0;
        for row in self.property.values() {
            reserved += row.reserve;
            total += row.quantity;
        }
        self.last_reserve_rate = if total > 0.0 { reserved / total } else { 0.0 };
        for row in self.property.values_mut() {
            row.sold_avg = Some(match row.sold_avg {
                Some(avg) => avg + (row.sold - avg) / window,
                None => row.sold,
            });
            row.sold_trend = Some(trend_step(row.sold_trend, row.sold, growth));
            row.made_trend = Some(trend_step(row.made_trend, row.produced, growth));
            row.made = row.produced;
            row.last_consumed = row.consumed;
            row.last_lost = row.lost;
            row.produced = 0.0;
            row.consumed = 0.0;
            row.spent = 0.0;
            row.lost = 0.0;
            row.reserve = 0.0;
            row.fresh = 0.0;
        }
    }

}

impl Firm {
    /// Raise bids for the inputs and capital a controlled firm's lines need,
    /// so a missed purchase is bid above the market price the next day and
    /// worn capital can be replaced.
    fn raise_controlled_input_bids(&mut self, market: &Market, factuals: &Factuals) {
        let mut goods = Vec::new();
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else { continue };
            for input in &process.inputs {
                if input.is_optional() || input.good == crate::game::good::TIME {
                    continue;
                }
                if input.is_bucket() {
                    goods.extend(input.bucket.iter().copied());
                } else {
                    goods.push(input.good);
                }
            }
        }
        // Haul is not a recipe input, but a missing transport good stops
        // the firm from taking the inputs it needs.
        for (&good, spec) in &factuals.goods {
            if spec.is_transport() && spec.is_buyable() && good != crate::game::good::TIME {
                goods.push(good);
            }
        }
        goods.sort_unstable();
        goods.dedup();
        for good in goods {
            if self.price_modes.get(&good).is_some_and(|m| m.bid.is_some()) {
                continue;
            }
            let price = market.price(good);
            if !(price.is_finite() && price > 0.0) {
                continue;
            }
            let want = price * 1.25;
            let bid = self.deal.bid_abs.entry(good).or_insert(want);
            if *bid < want {
                *bid = want;
            }
            if let Some(ceiling) = self.deal.ceiling.get_mut(&good) {
                if *ceiling < want {
                    *ceiling = want;
                }
            }
        }
    }
}
