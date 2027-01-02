//! The coin ledger: each currency's sources, sinks, and transfers per day.

use std::collections::BTreeMap;

/// Relative slack on [`CoinFlows::balances`], for floating-point sums.
pub const LEDGER_TOLERANCE: f64 = 1e-9;

/// One currency's coin over one day.
///
/// Holdings count every pop and firm listed on the market. Sources add
/// coin, sinks remove it, and transfers only move it between local actors.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoinFlows {
    /// Coin held at the start of the day.
    pub opening: f64,
    /// Coin held at the end of the day.
    pub closing: f64,
    /// Source. Coin made by production, whether a pop's job or a firm's line.
    pub minted: f64,
    /// Source. Coin the government printed. No V1 code writes this yet.
    pub printed: f64,
    /// Source. Coin paid in from outside the market. No V1 code writes this yet.
    pub border_in: f64,
    /// Sink. Coin paid out of the market. No V1 code writes this yet.
    pub border_out: f64,
    /// Sink. Coin lost to decay.
    pub decayed: f64,
    /// Sink. Coin destroyed by a process or consumed for a desire.
    pub destroyed: f64,
    /// Sink. Coin held by pops removed for falling under one household, when
    /// no other pop is left to merge into.
    pub pruned: f64,
    /// Coin paid from one local actor to another. Neither a source nor a sink.
    pub transfers: f64,
    /// Source. Ordinary coin created by fiduciary checking-bank loans today.
    pub fiduciary_created: f64,
    /// Sink. Ordinary coin destroyed by principal repayments on fiduciary loans today.
    pub fiduciary_retired_by_repayment: f64,
    /// Sink. Ordinary coin voluntarily destroyed by a bank from free coin to retire fiduciary credit today.
    pub fiduciary_retired_by_bank: f64,
    /// Sink. Ordinary coin destroyed during resolution of a failed fiduciary bank today.
    pub fiduciary_destroyed_on_failure: f64,
    /// Sink. Ordinary coin destroyed at closure by cutting depositor payouts.
    pub fiduciary_destroyed_by_deposit_haircut: f64,
    /// Sink. Ordinary coin destroyed at closure from randomly chosen holders across the economy.
    pub fiduciary_destroyed_scattered: f64,
    /// Informational (not a currency source or sink). Fiduciary credit transferred with sold loans.
    pub fiduciary_transferred_with_loans: f64,
    /// Informational (not a currency sink). Savings deposit claim losses written off today.
    pub savings_deposit_losses: f64,
    /// Informational (not a currency sink). Checking deposit claim losses written off today.
    pub checking_deposit_losses: f64,
}

/// # Fiduciary Flows
///
/// Daily fiduciary coin creation, retirement, and informational deposit-claim
/// losses returned by banking phases and closure steps for the coin ledger.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FiduciaryFlows {
    /// Ordinary coin created by new fiduciary loans.
    pub created: f64,
    /// Ordinary coin destroyed by loan principal repayments.
    pub retired_by_repayment: f64,
    /// Ordinary coin voluntarily destroyed by banks from free coin.
    pub retired_by_bank: f64,
    /// Ordinary coin destroyed during failed-bank resolution.
    pub destroyed_on_failure: f64,
    /// Ordinary coin destroyed at closure by cutting depositor payouts.
    pub destroyed_by_deposit_haircut: f64,
    /// Ordinary coin destroyed at closure from randomly chosen holders.
    pub destroyed_scattered: f64,
    /// Informational fiduciary credit transferred to buyers with sold loans.
    pub transferred_with_loans: f64,
    /// Informational savings deposit claim losses (not a coin sink).
    pub savings_deposit_losses: f64,
    /// Informational checking deposit claim losses (not a coin sink).
    pub checking_deposit_losses: f64,
}

impl FiduciaryFlows {
    /// # Add
    ///
    /// Accumulates [other] into this daily flow summary.
    pub fn add(&mut self, other: Self) {
        self.created += other.created;
        self.retired_by_repayment += other.retired_by_repayment;
        self.retired_by_bank += other.retired_by_bank;
        self.destroyed_on_failure += other.destroyed_on_failure;
        self.destroyed_by_deposit_haircut += other.destroyed_by_deposit_haircut;
        self.destroyed_scattered += other.destroyed_scattered;
        self.transferred_with_loans += other.transferred_with_loans;
        self.savings_deposit_losses += other.savings_deposit_losses;
        self.checking_deposit_losses += other.checking_deposit_losses;
    }

    /// # Apply To
    ///
    /// Books these fiduciary flows and deposit-claim losses onto [flows].
    pub fn apply_to(&self, flows: &mut CoinFlows) {
        flows.fiduciary_created += self.created;
        flows.fiduciary_retired_by_repayment += self.retired_by_repayment;
        flows.fiduciary_retired_by_bank += self.retired_by_bank;
        flows.fiduciary_destroyed_on_failure += self.destroyed_on_failure;
        flows.fiduciary_destroyed_by_deposit_haircut += self.destroyed_by_deposit_haircut;
        flows.fiduciary_destroyed_scattered += self.destroyed_scattered;
        flows.fiduciary_transferred_with_loans += self.transferred_with_loans;
        flows.savings_deposit_losses += self.savings_deposit_losses;
        flows.checking_deposit_losses += self.checking_deposit_losses;
    }
}

impl CoinFlows {
    /// # Sources
    ///
    /// Coin added today: minted, printed, and border in. Returns that sum.
    pub fn sources(&self) -> f64 {
        self.base_sources() + self.fiduciary_created
    }

    /// # Base Sources
    ///
    /// Non-fiduciary coin added today: minted, printed, and border in.
    pub fn base_sources(&self) -> f64 {
        self.minted + self.printed + self.border_in
    }

    /// # Sinks
    ///
    /// Coin removed today: base sinks plus fiduciary retirement and destruction.
    /// Deposit-claim losses are informational and excluded. Returns that sum.
    pub fn sinks(&self) -> f64 {
        self.base_sinks()
            + self.fiduciary_retired_by_repayment
            + self.fiduciary_retired_by_bank
            + self.fiduciary_destroyed_on_failure
            + self.fiduciary_destroyed_by_deposit_haircut
            + self.fiduciary_destroyed_scattered
    }

    /// # Base Sinks
    ///
    /// Non-fiduciary coin removed today: border out, decayed, destroyed, and pruned.
    pub fn base_sinks(&self) -> f64 {
        self.border_out + self.decayed + self.destroyed + self.pruned
    }

    /// # Net Fiduciary Flow
    ///
    /// Fiduciary coin created today less fiduciary coin retired or destroyed today.
    pub fn net_fiduciary_flow(&self) -> f64 {
        self.fiduciary_created
            - self.fiduciary_retired_by_repayment
            - self.fiduciary_retired_by_bank
            - self.fiduciary_destroyed_on_failure
            - self.fiduciary_destroyed_by_deposit_haircut
            - self.fiduciary_destroyed_scattered
    }

    /// # Imbalance
    ///
    /// Closing coin less opening coin plus sources less sinks. Returns that
    /// difference, which is 0 when no coin was made or lost off the books.
    pub fn imbalance(&self) -> f64 {
        self.closing - (self.opening + self.sources() - self.sinks())
    }

    /// # Balances
    ///
    /// Whether [`Self::imbalance`] is within [`LEDGER_TOLERANCE`] of the
    /// day's largest of opening, closing, sources, sinks, and 1. Returns
    /// that check.
    pub fn balances(&self) -> bool {
        let scale = self
            .opening
            .max(self.closing)
            .max(self.sources())
            .max(self.sinks())
            .max(1.0);
        self.imbalance().abs() <= LEDGER_TOLERANCE * scale
    }
}

/// The coin flows of one day, by currency good.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LedgerDay {
    /// The turn this day ran as.
    pub turn: u64,
    /// Each currency's flows, keyed by good id.
    pub coins: BTreeMap<usize, CoinFlows>,
}

/// Every recorded day, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoinLedger {
    /// One entry per turn run.
    pub days: Vec<LedgerDay>,
}

#[cfg(test)]
mod coin_flows_should {
    use super::CoinFlows;

    #[test]
    fn balance_when_closing_is_opening_plus_sources_less_sinks() {
        let flows = CoinFlows {
            opening: 100.0,
            minted: 3.0,
            decayed: 0.1,
            pruned: 2.0,
            transfers: 40.0,
            closing: 100.9,
            ..CoinFlows::default()
        };
        assert!(flows.imbalance().abs() < 1e-12);
        assert!(flows.balances());
    }

    #[test]
    fn not_balance_when_coin_moves_off_the_books() {
        let flows = CoinFlows {
            opening: 100.0,
            closing: 100.5,
            ..CoinFlows::default()
        };
        assert!((flows.imbalance() - 0.5).abs() < 1e-12);
        assert!(!flows.balances());
    }
}
