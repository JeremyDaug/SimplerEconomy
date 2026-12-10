//! Ownership rights recorded by a market.
//!
//! Shares of firms (and later other special goods) are tracked here rather
//! than in the main market file. Methods live in a separate `impl Market`.

use crate::game::actor::Actor;
use crate::game::market::Market;

/// A special good whose holders this market records.
///
/// `Firm` is the share of that firm. A holder is a pop. These rights are
/// not bought or sold here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OwnershipSubject {
    Firm(usize),
}

/// One pop's part of a special good.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OwnershipRight {
    pub subject: OwnershipSubject,
    pub holder: Actor,
    /// Part of `subject`, above 0 and at most 1.
    pub fraction: f64,
}

impl Market {
    pub fn issue_ownership(&mut self, subject: OwnershipSubject, pop: usize, fraction: f64) {
        debug_assert!(
            fraction.is_finite() && fraction > 0.0 && fraction <= 1.0,
            "fraction must be above 0 and at most 1, got {fraction}"
        );
        self.add_right(subject, pop, fraction);
    }

    /// # Transfer Ownership
    ///
    /// Moves `fraction` of `subject` from pop `from` to pop `to`.
    ///
    /// Both pops are not 0, and they are not the same pop. `from` holds at
    /// least `fraction`. A pop who already holds `subject` keeps one row.
    /// A remainder at or below `1e-9` drops that row. The move has no price.
    pub fn transfer_ownership(&mut self, subject: OwnershipSubject, from: usize, to: usize, fraction: f64) {
        debug_assert!(from != 0 && to != 0, "owner pop must not be 0");
        debug_assert!(from != to, "transfer needs two pops");
        debug_assert!(
            fraction.is_finite() && fraction > 0.0,
            "fraction must be above 0, got {fraction}"
        );
        let held = self.ownership_of(subject, Actor::Pop(from));
        debug_assert!(
            held + 1e-9 >= fraction,
            "pop {from} holds {held} and the transfer is {fraction}"
        );
        if let Some(row) = self
            .ownership
            .iter_mut()
            .find(|row| row.subject == subject && row.holder == Actor::Pop(from))
        {
            row.fraction -= fraction;
        }
        // A spent row is no longer a holder.
        self.ownership.retain(|row| {
            !(row.subject == subject && row.holder == Actor::Pop(from) && row.fraction <= 1e-9)
        });
        self.add_right(subject, to, fraction);
    }

    /// # Pass Ownership
    ///
    /// Moves every share pop `from` holds to pop `to`.
    ///
    /// Each subject moves in full through [`Self::transfer_ownership`].
    /// A pop with no shares moves nothing.
    pub fn pass_ownership(&mut self, from: usize, to: usize) {
        let held: Vec<(OwnershipSubject, f64)> = self
            .ownership
            .iter()
            .filter(|row| row.holder == Actor::Pop(from) && row.fraction > 0.0)
            .map(|row| (row.subject, row.fraction))
            .collect();
        for (subject, fraction) in held {
            self.transfer_ownership(subject, from, to, fraction);
        }
    }

    /// # Is Owned
    ///
    /// Whether at least one pop holds `subject`.
    ///
    /// No row for `subject` is unowned. Returns that answer.
    pub fn is_owned(&self, subject: OwnershipSubject) -> bool {
        self.ownership
            .iter()
            .any(|row| row.subject == subject && row.fraction > 0.0)
    }

    /// # Release Ownership
    ///
    /// Drops every share pop `pop` holds in the firms in `firms`.
    ///
    /// A share in any other subject stays. The firms' shares are no longer
    /// on issue. A pop with none of them changes nothing.
    pub fn release_ownership(&mut self, pop: usize, firms: &[usize]) {
        self.ownership.retain(|row| {
            let OwnershipSubject::Firm(id) = row.subject;
            !(row.holder == Actor::Pop(pop) && firms.contains(&id))
        });
    }

    /// # Holds Shares
    ///
    /// Whether pop `pop` owns part of any firm on this market.
    ///
    /// Returns true when it holds a fraction above 0 of some subject.
    pub fn holds_shares(&self, pop: usize) -> bool {
        self.ownership
            .iter()
            .any(|row| row.holder == Actor::Pop(pop) && row.fraction > 0.0)
    }

    /// # Firms Held By
    ///
    /// The firms pop `pop` owns part of on this market.
    ///
    /// Returns the ids of the firms it holds a fraction above 0 of, in
    /// ownership order.
    pub fn firms_held_by(&self, pop: usize) -> Vec<usize> {
        self.ownership
            .iter()
            .filter(|row| row.holder == Actor::Pop(pop) && row.fraction > 0.0)
            .map(|row| match row.subject {
                OwnershipSubject::Firm(id) => id,
            })
            .collect()
    }

    /// # Ownership Of
    ///
    /// The fraction of `subject` that `holder` owns.
    ///
    /// A holder with no row owns nothing. Returns that fraction.
    pub fn ownership_of(&self, subject: OwnershipSubject, holder: Actor) -> f64 {
        self.ownership
            .iter()
            .find(|row| row.subject == subject && row.holder == holder)
            .map(|row| row.fraction)
            .unwrap_or(0.0)
    }

    /// # Owners Of
    ///
    /// The pops holding a fraction of `subject`, largest share first.
    pub fn owners_of(&self, subject: OwnershipSubject) -> Vec<usize> {
        let mut holders: Vec<(usize, f64)> = self
            .ownership
            .iter()
            .filter_map(|row| match row.holder {
                Actor::Pop(pop) if row.subject == subject && row.fraction > 0.0 => Some((pop, row.fraction)),
                _ => None,
            })
            .collect();
        holders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        holders.into_iter().map(|(pop, _)| pop).collect()
    }

    /// # Issued Ownership
    ///
    /// The fractions of `subject`, added up.
    ///
    /// No rows for `subject` is 0. Returns that total.
    pub fn issued_ownership(&self, subject: OwnershipSubject) -> f64 {
        self.ownership
            .iter()
            .filter(|row| row.subject == subject)
            .map(|row| row.fraction)
            .sum()
    }

    /// # Add Right
    ///
    /// Adds `fraction` of `subject` to pop `pop`.
    ///
    /// A pop already holding `subject` keeps one row. `pop` is not 0.
    /// The issued total for `subject` stays within 1.
    fn add_right(&mut self, subject: OwnershipSubject, pop: usize, fraction: f64) {
        debug_assert!(pop != 0, "owner pop must not be 0");
        let holder = Actor::Pop(pop);
        // One holder is one row for this good.
        if let Some(row) = self
            .ownership
            .iter_mut()
            .find(|row| row.subject == subject && row.holder == holder)
        {
            row.fraction += fraction;
        } else {
            self.ownership.push(OwnershipRight {
                subject,
                holder,
                fraction,
            });
        }
        debug_assert!(
            self.issued_ownership(subject) <= 1.0 + 1e-9,
            "issued ownership must stay within 1, got {}",
            self.issued_ownership(subject)
        );
    }

    /// # With Friction
    ///
    /// Sets the market friction factor. Must be `>= 0.0`.
}
