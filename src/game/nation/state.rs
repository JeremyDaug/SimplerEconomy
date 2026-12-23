//! A nation's own state: goods on hand, the legitimacy and authority meters,
//! personality drift and institution membership.

use std::collections::HashMap;

use crate::game::factuals::Factuals;
use crate::game::personality::Personality;

use super::Nation;
use super::constants::{
    ANGER_LEGITIMACY_WEIGHT, AUTHORITY_DRIFT_RATE, CONTENT_BASELINE, ENFORCEMENT_GOOD,
    EPS_TIGHT, HAPPINESS_LEGITIMACY_WEIGHT, LEGITIMACY_DRIFT_RATE,
};

impl Nation {
    /// # Holding
    ///
    /// Units of `good` held. A good never held is 0.
    pub fn holding(&self, good: usize) -> f64 {
        self.property.get(&good).copied().unwrap_or(0.0)
    }

    /// # Receive
    ///
    /// Adds `units` of `good`. `units` is finite and `>= 0`.
    pub fn receive(&mut self, good: usize, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units > 0.0 {
            *self.property.entry(good).or_insert(0.0) += units;
        }
    }

    /// # Pay Out
    ///
    /// Removes up to `units` of `good`. Returns the units removed.
    pub fn pay_out(&mut self, good: usize, units: f64) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        let Some(held) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let take = units.min(*held).max(0.0);
        *held -= take;
        take
    }

    /// # Decay Goods
    ///
    /// Decays every good held by this nation according to its `decay_rate`
    /// in `factuals`. Returns the amount decayed per good so currency decay
    /// can be recorded on the coin ledger.
    pub fn decay_goods(&mut self, factuals: &Factuals) -> HashMap<usize, f64> {
        let mut decayed = HashMap::new();
        for (&good, qty) in &mut self.property {
            if *qty <= 0.0 {
                continue;
            }
            let rate = factuals
                .goods
                .get(&good)
                .map(|g| g.decay_rate.clamp(0.0, 1.0))
                .unwrap_or(0.0);
            if rate > 0.0 {
                let lost = *qty * rate;
                *qty = (*qty - lost).max(0.0);
                if lost > 0.0 {
                    decayed.insert(good, lost);
                }
            }
        }
        self.property.retain(|_, qty| *qty > EPS_TIGHT);
        decayed
    }

    /// # Legitimacy Target
    ///
    /// Household-weighted mood target.
    ///
    /// Content (no happiness, no anger) sits at 0.75. Happiness pushes
    /// toward 1.0. Anger pulls down. Fear and hope are ignored for now.
    /// Empty population returns 0.75.
    pub fn legitimacy_target(&self, actors: &crate::game::actors::Actors) -> f64 {
        let mut weight = 0.0;
        let mut sum = 0.0;
        for pop in actors.pops.values() {
            let h = pop.demographics.household.count.max(0.0);
            if h <= 0.0 { continue; }
            let happy = pop.sentiment.happiness();
            let angry = pop.sentiment.anger();
            // Content baseline 0.75, happiness adds up to 0.25, anger
            // subtracts up to 0.5.
            let score = (CONTENT_BASELINE + HAPPINESS_LEGITIMACY_WEIGHT * happy - ANGER_LEGITIMACY_WEIGHT * angry).clamp(0.0, 1.0);
            sum += score * h;
            weight += h;
        }
        if weight <= 0.0 { CONTENT_BASELINE } else { sum / weight }
    }

    /// # Authority Target
    ///
    /// Enforcement held (good 112) relative to enforcement need.
    ///
    /// Need is the enforcement from [`Self::bureaucracy_needs`] plus any
    /// temporary pressure. Holding at least `need` enforcement gives a
    /// target of 1.0; holding less pulls authority down proportionally.
    /// When `need <= 0`, returns 1.0. Drifts; does not snap.
    pub fn authority_target(&self, households: f64) -> f64 {
        let held = self.holding(ENFORCEMENT_GOOD).max(0.0);
        let (_, enforcement_need) = self.bureaucracy_needs(households);
        let need = enforcement_need + self.enforcement_pressure;
        if need <= 0.0 {
            return 1.0;
        }
        (held / need).clamp(0.0, 1.0)
    }

    /// # Drift Authority
    ///
    /// Moves authority 10% of the way toward `target`.
    pub fn drift_authority(&mut self, target: f64) {
        let target = target.clamp(0.0, 1.0);
        let target = (target + self.authority_push).clamp(0.0, 1.0);
        self.authority += (target - self.authority) * AUTHORITY_DRIFT_RATE;
        self.enforcement_pressure = 0.0;
        self.authority_push = 0.0;
    }

    /// # Drift Legitimacy
    ///
    /// Moves legitimacy 10% of the way toward `target`.
    ///
    /// `target` is clamped to `0..=1`. Later this target will come from
    /// average common-desire satisfaction, tax burden, and other factors.
    /// Authority is left for modules and military meter to raise.
    pub fn drift_legitimacy(&mut self, target: f64) {
        let target = target.clamp(0.0, 1.0);
        let target = (target + self.legitimacy_push).clamp(0.0, 1.0);
        self.legitimacy_push = 0.0;
        self.legitimacy += LEGITIMACY_DRIFT_RATE * (target - self.legitimacy);
        self.legitimacy = self.legitimacy.clamp(0.0, 1.0);
    }

    /// # Drift Personality
    ///
    /// Moves this nation's personality toward the weighted average of its
    /// leaders (ruler, senators, ministers) at `self.personality.gov_drift_rate()`.
    pub fn drift_personality(&mut self, leaders: &[(Personality, f64)]) {
        let total: f64 = leaders
            .iter()
            .filter(|(_, w)| w.is_finite() && *w > 0.0)
            .map(|(_, w)| *w)
            .sum();
        if total <= 0.0 {
            return;
        }
        let mut avg = Personality::default();
        for (p, w) in leaders {
            if !w.is_finite() || *w <= 0.0 {
                continue;
            }
            let frac = *w / total;
            avg.aggression += p.aggression * frac;
            avg.novelty += p.novelty * frac;
            avg.centralization += p.centralization * frac;
            avg.intervention += p.intervention * frac;
            avg.cooperation += p.cooperation * frac;
        }
        let rate = self.personality.gov_drift_rate();
        self.personality = self.personality.inherit(&avg, rate);
    }

    /// # Join Institution
    ///
    /// Links `institution` to this nation and records the reverse
    /// pointer. Idempotent.
    pub fn join_institution(&mut self, institution: &mut crate::game::institution::Institution) {
        institution.nation_id = Some(self.id);
        if !self.institutions.contains(&institution.id) {
            self.institutions.push(institution.id);
        }
    }

    /// # Leave Institution
    ///
    /// Clears the link both ways.
    pub fn leave_institution(&mut self, institution: &mut crate::game::institution::Institution) {
        if institution.nation_id == Some(self.id) {
            institution.nation_id = None;
        }
        self.institutions.retain(|&id| id != institution.id);
    }
}
