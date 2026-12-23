//! Gameplay tunables for actor-to-actor relations and public reputation.

use serde::{Deserialize, Serialize};

/// Default cooperation at or above which a firm befriends peers in daily diplomacy.
pub const DIPLOMACY_COOPERATIVE_THRESHOLD: f64 = 0.0;
/// Default cooperation at or below which a firm antagonizes same-industry rivals.
pub const DIPLOMACY_HOSTILE_THRESHOLD: f64 = -0.20;

/// Default minimum mutual relation (both directions) required to form a Partnership.
pub const PARTNERSHIP_MIN_RELATION: f64 = 0.15;
/// Default minimum mutual relation (both directions) required to form or co-found an Association.
pub const ASSOCIATION_MIN_RELATION: f64 = 0.12;
/// Default minimum mutual relation (both directions) required for a non-Association to jump straight to a Trust.
pub const DIRECT_TRUST_MIN_RELATION: f64 = 0.25;
/// Default easier minimum mutual relation (both directions) for an existing Association to upgrade to a Trust.
pub const TRUST_UPGRADE_MIN_RELATION: f64 = 0.05;
/// Default mutual relation seeded between a newly co-founded Association and each of its founders.
pub const ASSOCIATION_COFOUND_SEED_RELATION: f64 = 0.25;

/// Tunables for [`crate::game::relations::RelationsStore`] and its consumers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RelationsConfig {
    /// Daily fractional decay of relations and reputations toward 0.0.
    pub daily_decay: f64,
    /// Daily pull of asymmetric relations (A -> B) and (B -> A) toward their midpoint.
    pub symmetry_drift: f64,
    /// Values with absolute magnitude below this threshold are pruned from sparse maps.
    pub prune_epsilon: f64,
    /// Minimum mutual relation (both directions) required to form a Partnership.
    pub partnership_min_relation: f64,
    /// Minimum mutual relation (both directions) required to form or co-found an Association.
    pub association_min_relation: f64,
    /// Minimum mutual relation (both directions) required for a non-Association to jump straight to a Trust.
    pub direct_trust_min_relation: f64,
    /// Easier minimum mutual relation (both directions) required for an existing Association to upgrade to a Trust.
    pub trust_upgrade_min_relation: f64,
    /// Base directional relation nudge per trade scaled by relative trade size.
    pub trade_relation_scale: f64,
    /// Base local reputation nudge per trade scaled by relative trade size.
    pub trade_reputation_scale: f64,
    /// Maximum daily trade-driven relation gain per ordered actor pair.
    pub trade_daily_pair_cap: f64,
    /// Maximum fraction of the half-spread (bid - ask) / 2 a firm can tilt in a special offer.
    pub special_offer_max_tilt: f64,
    /// Goodwill/badwill multiplier on a special offer's relative concession value.
    pub special_offer_goodwill_scale: f64,
    /// Daily relation gain when a firm actively befriends a target firm.
    pub diplomacy_befriend_delta: f64,
    /// Daily relation penalty when a firm actively antagonizes a rival firm.
    pub diplomacy_antagonize_delta: f64,
    /// Cooperation at or above which a firm befriends peers in daily diplomacy.
    pub diplomacy_cooperative_threshold: f64,
    /// Cooperation at or below which a firm antagonizes same-industry rivals.
    pub diplomacy_hostile_threshold: f64,
    /// Maximum diplomacy targets a single firm acts on per day.
    pub diplomacy_max_actions_per_firm: usize,
    /// Seller-choice weight multiplier per unit of buyer affinity during random deal picks.
    pub loyalty_weight: f64,
    /// Fractional effective-ask preference per unit of buyer affinity during lowest-ask picks.
    pub loyalty_price_bias: f64,
    /// Minimum combined credit score affinity(bank, borrower) required for a new bank loan.
    pub bank_min_credit_score: f64,
    /// Loan rate spread sensitivity to borrower credit score.
    pub bank_rate_spread_scale: f64,
    /// Depositor bank-selection weight on bank affinity alongside deposit rate.
    pub bank_depositor_rep_weight: f64,
    /// Relation penalty from bank to borrower on loan default.
    pub bank_default_relation_hit: f64,
    /// Local reputation penalty on borrower on loan default.
    pub bank_default_reputation_hit: f64,
    /// Maximum local reputation penalty on a failing bank wiping depositors.
    pub bank_failure_reputation_hit: f64,
    /// Sensitivity of Nation::foreign_risk_multiplier to sovereign foreign_reputation.
    pub foreign_debt_rep_scale: f64,
    /// Maximum fractional import/export external-price adjustment from foreign_reputation.
    pub foreign_trade_price_scale: f64,
    /// Daily blend rate of market-wide market_trust toward the market's average trust signal.
    pub market_trust_blend_rate: f64,
    /// Net daily downward drain subtracted from market_trust (trust erodes unless sustained).
    pub market_trust_daily_drain: f64,
    /// Same-sign suppression strength: deltas matching the sign of market_trust are scaled by
    /// (1 - damping * market_trust.abs()), floored at 0.15.
    pub market_trust_same_sign_damping: f64,
    // TODO(crime-and-corruption): reduce or remove this temporary downward pull once crime,
    // corruption, and law & order introduce genuinely malicious actors.
    /// Temporary daily downward pull on local reputation (pre-crime stand-in for bad actors).
    pub pre_crime_reputation_pull: f64,
    // TODO(crime-and-corruption): reduce or remove this temporary downward pull once crime,
    // corruption, and law & order introduce genuinely malicious actors.
    /// Multiplier of pre_crime_reputation_pull applied daily to foreign reputation.
    pub pre_crime_foreign_pull_scale: f64,
    // TODO(crime-and-corruption): reduce or remove this temporary downward pull once crime,
    // corruption, and law & order introduce genuinely malicious actors.
    /// Multiplier of pre_crime_reputation_pull applied daily to positive bilateral relations.
    pub pre_crime_relation_pull_scale: f64,
    /// Strength of diminishing returns near +/-1: a delta pushing further from 0 is scaled by
    /// (1 - current.abs()).powf(strength). 0 disables.
    pub extreme_diminishing_strength: f64,
}

impl Default for RelationsConfig {
    fn default() -> Self {
        Self {
            daily_decay: 0.005,
            symmetry_drift: 0.03,
            prune_epsilon: 1e-3,
            partnership_min_relation: PARTNERSHIP_MIN_RELATION,
            association_min_relation: ASSOCIATION_MIN_RELATION,
            direct_trust_min_relation: DIRECT_TRUST_MIN_RELATION,
            trust_upgrade_min_relation: TRUST_UPGRADE_MIN_RELATION,
            trade_relation_scale: 0.04,
            trade_reputation_scale: 0.004,
            trade_daily_pair_cap: 0.08,
            special_offer_max_tilt: 0.25,
            special_offer_goodwill_scale: 0.12,
            diplomacy_befriend_delta: 0.025,
            diplomacy_antagonize_delta: 0.030,
            diplomacy_cooperative_threshold: DIPLOMACY_COOPERATIVE_THRESHOLD,
            diplomacy_hostile_threshold: DIPLOMACY_HOSTILE_THRESHOLD,
            diplomacy_max_actions_per_firm: 2,
            loyalty_weight: 0.60,
            loyalty_price_bias: 0.05,
            bank_min_credit_score: -0.45,
            bank_rate_spread_scale: 0.30,
            bank_depositor_rep_weight: 0.40,
            bank_default_relation_hit: -0.35,
            bank_default_reputation_hit: -0.20,
            bank_failure_reputation_hit: -0.50,
            foreign_debt_rep_scale: 0.25,
            foreign_trade_price_scale: 0.08,
            market_trust_blend_rate: 0.09,
            market_trust_daily_drain: 0.003,
            market_trust_same_sign_damping: 0.70,
            pre_crime_reputation_pull: 0.020,
            pre_crime_foreign_pull_scale: 1.0,
            pre_crime_relation_pull_scale: 0.25,
            extreme_diminishing_strength: 2.5,
        }
    }
}

impl RelationsConfig {
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        if !self.daily_decay.is_finite() || !(0.0..=1.0).contains(&self.daily_decay) {
            problems.push("relations.daily_decay must be in 0..=1".into());
        }
        if !self.symmetry_drift.is_finite() || !(0.0..=1.0).contains(&self.symmetry_drift) {
            problems.push("relations.symmetry_drift must be in 0..=1".into());
        }
        if !self.prune_epsilon.is_finite() || self.prune_epsilon < 0.0 {
            problems.push("relations.prune_epsilon must be >= 0".into());
        }
        for (name, val) in [
            ("relations.partnership_min_relation", self.partnership_min_relation),
            ("relations.association_min_relation", self.association_min_relation),
            ("relations.direct_trust_min_relation", self.direct_trust_min_relation),
            ("relations.trust_upgrade_min_relation", self.trust_upgrade_min_relation),
            ("relations.bank_min_credit_score", self.bank_min_credit_score),
        ] {
            if !val.is_finite() || !(-1.0..=1.0).contains(&val) {
                problems.push(format!("{name} must be in -1..=1"));
            }
        }
        if !self.special_offer_max_tilt.is_finite() || !(0.0..=1.0).contains(&self.special_offer_max_tilt) {
            problems.push("relations.special_offer_max_tilt must be in 0..=1".into());
        }
        if !self.foreign_trade_price_scale.is_finite() || !(0.0..=0.5).contains(&self.foreign_trade_price_scale) {
            problems.push("relations.foreign_trade_price_scale must be in 0..=0.5".into());
        }
    }
}
