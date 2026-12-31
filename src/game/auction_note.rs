//! Per-actor valuation notes for auctioned goods.
//!
//! Treated like other process valuations: output value is what was sold or
//! personally used. The auctioned good itself is capital that is not used
//! up, so its effective cost is 0. Opportunity cost is left for later.
//!
//! The safe share comes from today's actual yield, not the recipe.
//! Baseline output is always safe to decay. The extra produced today is
//! not. Loss on decayed units is `price * (1 - baseline/actual)`.
//! Realized profit is compared to the pure baseline to decide whether an
//! optional still pays.

use crate::game::util::HashMap;

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::pop::Pop;
use crate::game::process::{InputEffect, InputType, Process};

/// Smoothed private stream for one auctioned good.
#[derive(Debug, Clone, Copy, Default)]
pub struct AuctionNote {
    /// Smoothed realized daily value per unit held.
    pub daily: f64,
    /// Fraction of today's output that is the free baseline (safe to decay).
    /// 1.0 means actual yield matched the baseline. Lower means extras were made.
    pub safe_share: f64,
    /// Smoothed optional-input cost per unit held.
    pub optional_cost: f64,
    /// Days this note has been updated.
    pub days: u32,
    /// Whether the last run used an optional booster.
    pub using_optional: bool,
    /// Last bid this actor posted for this good. Steps across days.
    pub bid: f64,
    /// Last reasonable ask this actor posted for this good. Steps across days.
    pub ask: f64,
}

/// Weight for the newest day when smoothing.
const SMOOTH: f64 = 0.25;

/// Baseline yield and optional cost from the process definition.
///
/// Used only as the ex-ante check and as the baseline denominator.
/// The realized safe share comes from actual output, not from this.
#[derive(Debug, Clone, Copy)]
pub struct Baseline {
    /// Output per unit of capital with no optionals.
    pub baseline: f64,
    /// Market cost of the optional inputs per unit of capital.
    pub optional_cost: f64,
    /// Extra output the optionals can add, from the recipe.
    pub extra: f64,
}

/// # Baseline
///
/// The free yield and the optional cost for a process that takes `capital`
/// and produces `output`. Auctioned capital is priced at 0.
pub fn baseline_of(process: &Process, capital: usize, output: usize, market: &Market) -> Option<Baseline> {
    let base = process.outputs.iter().find(|o| o.good == output).map(|o| o.amount)?;
    if base <= 0.0 {
        return None;
    }
    let mut extra = 0.0;
    let mut cost = 0.0;
    for input in process.optional_inputs() {
        if input.good == TIME || input.good == capital {
            continue;
        }
        if let Some(effects) = input.optional_effects() {
            for effect in effects {
                // Holdings are unknown, so the slot's current good serves it.
                if let InputEffect::Output(share) = effect.scaled(input.effect_scale(input.good)) {
                    extra += base * share;
                }
            }
        }
        if matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            cost += input.amount * market.price(input.good);
        }
    }
    Some(Baseline { baseline: base, optional_cost: cost, extra })
}

/// # Optional Pays Ex Ante
///
/// Whether the recipe says the optional is worth trying.
///
/// Extra output is priced at `output_price`. Auctioned capital costs 0.
/// Returns true when that value exceeds the optional input cost.
pub fn optional_pays(base: &Baseline, output_price: f64) -> bool {
    base.extra * output_price > base.optional_cost + 1e-9
}

/// Realized safe share from today's numbers.
///
/// `baseline_units` is what the free path would have made. `actual` is
/// what was produced. Baseline is always safe. Returns `baseline/actual`,
/// or 1.0 when nothing extra was made.
pub fn realized_safe_share(baseline_units: f64, actual: f64) -> f64 {
    if actual <= baseline_units || actual <= 0.0 {
        1.0
    } else {
        (baseline_units / actual).clamp(0.0, 1.0)
    }
}

/// Units of `produced` that can decay without a penalty.
pub fn safe_to_decay(produced: f64, safe_share: f64) -> f64 {
    (produced * safe_share.clamp(0.0, 1.0)).max(0.0)
}

/// Realized profit per unit held.
///
/// Gain is sold + consumed at `price`. Loss is the unsafe share of the
/// decayed units at `price`. Optional cost is already per held unit.
/// Returns that net.
pub fn realized_profit(sold_used: f64, decayed: f64, price: f64, safe_share: f64, optional_cost: f64, held: f64) -> f64 {
    if held < 1.0 {
        return 0.0;
    }
    let gain = sold_used * price;
    let loss = decayed * price * (1.0 - safe_share);
    (gain - loss) / held - optional_cost
}

/// # Note Auction Streams
///
/// Updates every actor's note from today's actual output.
///
/// Safe share is `baseline / actual`. Loss on decayed units is
/// `price * (1 - safe_share)`. Realized profit is smoothed into the note.
/// The pure baseline profit is not stored here; planning compares against
/// it when deciding whether to keep an optional.
pub fn note_streams(
    market: &Market,
    factuals: &Factuals,
    pops: &mut HashMap<usize, Pop>,
    firms: &mut HashMap<usize, Firm>,
) {
    if factuals.auction_uses.is_empty() {
        return;
    }
    for pop in pops.values_mut() {
        let holdings: Vec<(usize, f64)> = factuals.auction_uses.keys().map(|&g| (g, pop.holding(g))).collect();
        note_one(market, factuals, &mut pop.auction_notes, &pop.property, &holdings);
    }
    for firm in firms.values_mut() {
        let holdings: Vec<(usize, f64)> = factuals.auction_uses.keys().map(|&g| (g, firm.holding(g))).collect();
        note_one(market, factuals, &mut firm.auction_notes, &firm.property, &holdings);
    }
}

fn note_one<R>(
    market: &Market,
    factuals: &Factuals,
    notes: &mut HashMap<usize, AuctionNote>,
    property: &HashMap<usize, R>,
    holdings: &[(usize, f64)],
) where
    R: HasFlow,
{
    for &(capital, held) in holdings {
        if held < 1.0 {
            continue;
        }
        let uses = &factuals.auction_uses[&capital];
        let mut gain = 0.0;
        let mut loss = 0.0;
        let mut opt_cost = 0.0;
        let mut safe: f64 = 1.0;
        for au in uses {
            let price = market.price(au.output);
            if price <= 0.0 {
                continue;
            }
            let row = property.get(&au.output);
            let produced = row.map(|r| r.produced()).unwrap_or(0.0);
            let flow = row.map(|r| r.sold() + r.consumed()).unwrap_or(0.0);
            let lost = row.map(|r| r.lost()).unwrap_or(0.0);
            gain += flow * price;
            if let Some(process) = factuals.get_process(au.process) {
                if let Some(base) = baseline_of(process, capital, au.output, market) {
                    let baseline_units = base.baseline * held;
                    let share = realized_safe_share(baseline_units, produced);
                    safe = safe.min(share);
                    loss += lost * price * (1.0 - share);
                    opt_cost += base.optional_cost;
                }
            }
        }
        let today = if held >= 1.0 { (gain - loss) / held - opt_cost } else { 0.0 };
        apply_note(notes, capital, today, safe, opt_cost);
    }
}

fn apply_note(notes: &mut HashMap<usize, AuctionNote>, capital: usize, today: f64, safe_share: f64, optional_cost: f64) {
    let note = notes.entry(capital).or_default();
    note.daily = note.daily + SMOOTH * (today - note.daily);
    note.safe_share = note.safe_share + SMOOTH * (safe_share - note.safe_share);
    note.optional_cost = note.optional_cost + SMOOTH * (optional_cost - note.optional_cost);
    note.days = note.days.saturating_add(1);
}

trait HasFlow {
    fn sold(&self) -> f64;
    fn consumed(&self) -> f64;
    fn lost(&self) -> f64;
    fn produced(&self) -> f64;
}
impl HasFlow for crate::game::pop_property::PopPRow {
    fn sold(&self) -> f64 { self.sold }
    fn consumed(&self) -> f64 { self.consumed }
    fn lost(&self) -> f64 { self.lost }
    fn produced(&self) -> f64 { self.produced }
}
impl HasFlow for crate::game::firm::FirmPRow {
    fn sold(&self) -> f64 { self.sold }
    fn consumed(&self) -> f64 { self.consumed }
    fn lost(&self) -> f64 { self.lost }
    fn produced(&self) -> f64 { self.produced }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::process::{Process, ProcessInput, ProcessOutput, InputType, InputEffect};

    #[test]
    fn realized_share_uses_actual_not_recipe() {
        // Baseline 1 per land. Made 2 today from 1 land. Safe share is 0.5.
        let share = realized_safe_share(1.0, 2.0);
        assert!((share - 0.5).abs() < 1e-9);
        // Made only the baseline. Fully safe.
        assert!((realized_safe_share(1.0, 1.0) - 1.0).abs() < 1e-9);
        // Made less than baseline. Still fully safe.
        assert!((realized_safe_share(1.0, 0.5) - 1.0).abs() < 1e-9);
        assert!((safe_to_decay(4.0, share) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn realized_profit_penalizes_only_the_extra() {
        // Sold 1, decayed 1, price 2, safe share 0.5, no optional cost, 1 held.
        // Gain 2, loss 2 * 0.5 = 1, net 1.
        let net = realized_profit(1.0, 1.0, 2.0, 0.5, 0.0, 1.0);
        assert!((net - 1.0).abs() < 1e-9);
        // Pure baseline (share 1.0) has no loss.
        let base = realized_profit(1.0, 1.0, 2.0, 1.0, 0.0, 1.0);
        assert!((base - 2.0).abs() < 1e-9);
    }

    #[test]
    fn baseline_counts_the_optional_at_its_current_goods_efficiency() {
        // The slot's current good is steel at efficiency 2, so an output
        // bonus of 0.5 on a base of 1 counts 1.0. A slot with no effect
        // ignores efficiency.
        let slot = |efficiency: Vec<f64>| {
            ProcessInput::new(9, 1.0, true, InputType::Destroyed, true)
                .with_bucket(vec![9, 10])
                .with_efficiency(efficiency)
                .with_optional(InputEffect::Output(0.5))
        };
        let build = |input: ProcessInput| {
            Process::new(48, "land use", 0)
                .with_input(ProcessInput::new(47, 1.0, true, InputType::Capital, false))
                .with_input(input)
                .with_output(ProcessOutput::new(48, 1.0, false))
        };
        let market = Market::new(1);
        near(baseline_of(&build(slot(vec![2.0, 1.0])), 47, 48, &market).unwrap().extra, 1.0);
        near(baseline_of(&build(slot(vec![1.0, 2.0])), 47, 48, &market).unwrap().extra, 0.5);
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn optional_pays_when_extra_beats_cost() {
        let process = Process::new(48, "land use", 0)
            .with_input(ProcessInput::new(47, 1.0, true, InputType::Capital, false))
            .with_input(
                ProcessInput::new(9, 1.0, true, InputType::Destroyed, true)
                    .with_optional(InputEffect::Output(1.0)),
            )
            .with_output(ProcessOutput::new(48, 1.0, false));
        let mut market = Market::new(1);
        market.set_amv(9, 1.0);
        market.set_amv(48, 2.0);
        let base = baseline_of(&process, 47, 48, &market).expect("base");
        assert!(optional_pays(&base, 2.0));
        assert!(!optional_pays(&base, 0.5));
    }
}
