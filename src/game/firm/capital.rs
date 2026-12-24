//! Firm capital: depreciation, own-capital tracking, and rot booking.
//!
//! Split from plan.rs.

use super::Firm;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::{Process, InputType};
use crate::game::pop::market_price;
use super::{CapitalCost, capital_life_days};

impl Firm {
    pub fn is_depreciated(&self, factuals: &Factuals, good: usize) -> bool {
        let rots = factuals
            .get_good(good)
            .and_then(|spec| capital_life_days(spec.working_decay()))
            .is_some();
        if !rots {
            return false;
        }
        let mut capital = false;
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            if process.outputs.iter().any(|row| row.good == good) {
                return false;
            }
            capital |= process.inputs.iter().any(|input| {
                input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
            });
        }
        capital
    }

    /// # Is Own Capital
    ///
    /// Whether `good` is capital this firm makes for itself.
    ///
    /// `factuals` supplies the processes and goods. That is a good one of
    /// its lines takes as required [`InputType::Capital`], that one of its
    /// lines puts out, and that rots, see [`capital_life_days`]. Returns
    /// that check.
    pub fn is_own_capital(&self, factuals: &Factuals, good: usize) -> bool {
        let rots = factuals
            .get_good(good)
            .and_then(|spec| capital_life_days(spec.working_decay()))
            .is_some();
        let mut makes = false;
        let mut capital = false;
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            makes |= process.outputs.iter().any(|row| row.good == good);
            capital |= process.inputs.iter().any(|input| {
                input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
            });
        }
        rots && makes && capital
    }

    /// # Capital Need
    ///
    /// Units of `good` this firm's lines keep as capital.
    ///
    /// `factuals` supplies the processes. Each line whose process takes
    /// `good` as required [`InputType::Capital`] needs its runs, its target
    /// or what it attempted when it has none, times that amount. A bucket
    /// slot's need is all on its current good, and a member after it needs
    /// only what the members before it in
    /// [`crate::game::process::ProcessInput::draw_order`] do not hold, so the
    /// slot is not counted once for each member. Returns the sum.
    pub fn capital_need(&self, factuals: &Factuals, good: usize) -> f64 {
        self.production_lines()
            .filter_map(|line| {
                let process = factuals.get_process(line.process)?;
                let runs = line.target.unwrap_or(line.attempted);
                let need: f64 = process
                    .inputs
                    .iter()
                    .filter(|input| {
                        input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
                    })
                    .map(|input| self.member_need(input, good, runs * input.amount))
                    .sum();
                Some(need)
            })
            .sum()
    }

    /// # Member Need
    ///
    /// The part of `need` units of the slot `input` that falls on its member
    /// `good`.
    ///
    /// A one-good slot, or the slot's current good, takes all of it. Any
    /// other member takes what is left after the members before it in
    /// [`crate::game::process::ProcessInput::draw_order`] cover it from their
    /// holdings. Returns those units.
    fn member_need(&self, input: &crate::game::process::ProcessInput, good: usize, need: f64) -> f64 {
        if !input.is_bucket() || good == input.good {
            return need;
        }
        let mut left = need;
        for member in input.draw_order() {
            if member == good {
                break;
            }
            left -= self.holding(member).min(left);
        }
        left.max(0.0)
    }

    /// # Note Capital
    ///
    /// Puts `units` of `good` that cost `cost` on [`Self::capital_costs`].
    ///
    /// `factuals` supplies the goods and processes. Only a good
    /// [`Self::is_depreciated`] takes, with a positive cost and units, is
    /// noted. The cost is spread evenly over [`capital_life_days`] of the
    /// good's decay rate.
    pub fn note_capital(&mut self, factuals: &Factuals, good: usize, units: f64, cost: f64) {
        if !(units > 0.0 && cost > 0.0) || !self.is_depreciated(factuals, good) {
            return;
        }
        let Some(days) = factuals.get_good(good).and_then(|spec| capital_life_days(spec.working_decay())) else {
            return;
        };
        self.capital_costs.push(CapitalCost { good, units, per_day: cost / days as f64, days_left: days });
    }

    /// # Book Rot
    ///
    /// Books tonight's rot and the day's depreciation.
    ///
    /// Run after [`Self::decay_goods`]. `market` prices the goods, every
    /// good at 1 without one, and `factuals` supplies the goods and
    /// processes. Each good's [`FirmPRow::lost`] at that price is added to
    /// [`FirmBudget::rot_cost`], except a good [`Self::is_depreciated`]
    /// takes. A good [`Self::is_own_capital`] takes is split on the books:
    /// its [`Self::own_capital`] units lose their share of the night's rot,
    /// up to their units times [`crate::game::good::Good::working_decay`], and that share is
    /// not booked.
    /// The rest of the rot is the stock's and is booked. Then the own units,
    /// at most the row's quantity, are topped up from stock to
    /// [`Self::capital_need`], and the units moved are put on
    /// [`Self::capital_costs`] at that price over [`capital_life_days`].
    /// The first night, the capital the firm holds beyond the units
    /// already noted is put on [`Self::capital_costs`] at that price with
    /// [`Self::note_capital`], so capital it started with is depreciated
    /// too. Then each capital cost adds its `per_day` to
    /// [`FirmBudget::depreciation`] and loses a day, and a cost with no days
    /// left is dropped.
    pub fn book_rot(&mut self, market: Option<&Market>, factuals: &Factuals) {
        let mut goods: Vec<usize> = self.property.keys().copied().collect();
        goods.sort_unstable();
        let mut rot = 0.0;
        for good in goods {
            if self.is_depreciated(factuals, good) {
                continue;
            }
            let price = market_price(market, good);
            let (lost, quantity) = {
                let row = &self.property[&good];
                (row.lost, row.quantity)
            };
            if !self.is_own_capital(factuals, good) {
                rot += lost * price;
                continue;
            }
            let Some(days) = factuals.get_good(good).and_then(|spec| capital_life_days(spec.working_decay())) else {
                rot += lost * price;
                continue;
            };
            let rate = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
            let own = self.own_capital.get(&good).copied().unwrap_or(0.0);
            // The own tools' share of tonight's rot is depreciated, not booked.
            let own_lost = lost.min(own * rate);
            rot += (lost - own_lost) * price;
            let kept = (own - own_lost).min(quantity).max(0.0);
            let moved = (self.capital_need(factuals, good).min(quantity) - kept).max(0.0);
            if moved > 0.0 && price > 0.0 {
                let cost = moved * price;
                self.capital_costs.push(CapitalCost { good, units: moved, per_day: cost / days as f64, days_left: days });
            }
            self.own_capital.insert(good, kept + moved);
        }
        debug_assert!(rot.is_finite() && rot >= 0.0);
        self.budget.rot_cost += rot;
        if !self.capital_seeded {
            self.capital_seeded = true;
            let mut held: Vec<(usize, f64)> =
                self.property.iter().map(|(&good, row)| (good, row.quantity)).collect();
            held.sort_by_key(|&(good, _)| good);
            for (good, quantity) in held {
                let noted: f64 =
                    self.capital_costs.iter().filter(|cost| cost.good == good).map(|cost| cost.units).sum();
                let units = quantity - noted;
                self.note_capital(factuals, good, units, units * market_price(market, good));
            }
        }
        let mut depreciation = 0.0;
        for cost in &mut self.capital_costs {
            depreciation += cost.per_day;
            cost.days_left -= 1;
        }
        self.capital_costs.retain(|cost| cost.days_left > 0);
        debug_assert!(depreciation.is_finite() && depreciation >= 0.0);
        self.budget.depreciation += depreciation;
    }

}
