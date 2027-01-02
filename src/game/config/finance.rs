//! Tunables for banking and finance modules.

use serde::{Deserialize, Serialize};

/// Shortest sale window, in days, before unsold defaulted loans of a failed bank may be forgiven.
pub const FINANCE_FAILED_BANK_LOAN_SALE_DAYS: u32 = 5;
/// Days of finance history kept for the Finance screen.
pub const FINANCE_HISTORY_DAYS: u32 = 200;
/// Days of history the Finance screen keeps at most.
pub const FINANCE_HISTORY_DAYS_MAX: u32 = 200;
/// Weight of demand in a finance-module adoption score.
pub const FINANCE_ADOPTION_DEMAND_WEIGHT: f64 = 1.0;
/// Weight of profit in a finance-module adoption score.
pub const FINANCE_ADOPTION_PROFIT_WEIGHT: f64 = 1.0;
/// Weight of personality in a finance-module adoption score.
pub const FINANCE_ADOPTION_PERSONALITY_WEIGHT: f64 = 0.8;
/// Weight of fit in a finance-module adoption score.
pub const FINANCE_ADOPTION_FIT_WEIGHT: f64 = 0.5;
/// Base chance an AI firm adds a finance module on an evaluation day.
pub const FINANCE_ADOPTION_BASE_CHANCE: f64 = 0.012;
/// Highest chance an AI firm adds a finance module on an evaluation day.
pub const FINANCE_ADOPTION_MAX_CHANCE: f64 = 0.30;
/// Factor applied to the adoption chance for each finance module the firm already holds.
pub const FINANCE_ADOPTION_MODULE_DECAY: f64 = 0.75;
/// Base chance an AI firm winds down a finance module on an evaluation day.
pub const FINANCE_DROP_BASE_CHANCE: f64 = 0.08;
/// Highest chance an AI firm winds down a finance module on an evaluation day.
pub const FINANCE_DROP_MAX_CHANCE: f64 = 0.25;
/// Days between finance-module adoption and drop evaluations.
pub const FINANCE_EVALUATION_DAYS: u32 = 10;
/// Youngest age, in days, at which a firm may add a finance module.
pub const FINANCE_ADOPTION_MIN_AGE_DAYS: u32 = 30;
/// Youngest age, in days, at which a finance module may be wound down.
pub const FINANCE_DROP_MIN_AGE_DAYS: u32 = 90;
/// Days of expected labor counted in a new finance firm's startup capital.
pub const FINANCE_STARTUP_LABOR_DAYS: f64 = 15.0;
/// Clerical work needed to set up a new finance module.
pub const FINANCE_SETUP_CLERICAL: f64 = 2.0;
/// Firm coin must be at least this multiple of the median live firm's coin.
pub const FINANCE_ADOPTION_MIN_WEALTH_RATIO: f64 = 1.25;
/// Days of the module's daily upkeep the firm must hold as spare capital.
pub const FINANCE_ADOPTION_CAPITAL_DAYS: f64 = 60.0;
/// Bank-count scale in the saturation term. More banks lower the chance.
pub const FINANCE_ADOPTION_SATURATION_BANKS: f64 = 4.0;
/// Consecutive days a module's book may stay tiny before it may be dropped.
pub const FINANCE_DROP_TINY_DAYS: u32 = 30;
/// Book below this multiple of one day of upkeep counts as tiny.
pub const FINANCE_DROP_TINY_UPKEEP_RATIO: f64 = 20.0;
/// Share of an issuer's outstanding shares a neutral mutual fund may own.
pub const FINANCE_FUND_OWNERSHIP_LIMIT: f64 = 0.10;
/// Performing-loan sale price, as a share of principal, when a failed bank sells loans.
pub const FINANCE_PERFORMING_LOAN_SALE_RATIO: f64 = 0.90;
/// Defaulted-loan sale price, as a share of carrying value, when a failed bank sells loans.
pub const FINANCE_DEFAULTED_LOAN_SALE_RATIO: f64 = 0.50;
/// Multiplier applied to loan sale prices after the first sale window.
pub const FINANCE_CLOSING_DEEPER_DISCOUNT_RATIO: f64 = 0.50;
/// Minimum personality aggression at which a bank may move money between its own bank books.
pub const FINANCE_BOOK_TRANSFER_AGGRESSION: f64 = 0.5;
/// Arrears share at or above which automatic player banking treats a savings bank as troubled.
pub const FINANCE_TROUBLED_ARREARS_RATIO: f64 = 0.5;
/// Share of a checking bank's required reserves that may be missing before automatic depositors treat it as troubled.
pub const FINANCE_CHECKING_TROUBLE_SHORTFALL_RATIO: f64 = 0.01;
/// Base chance an AI checking bank enables fiduciary credit on an evaluation day.
pub const FINANCE_FIDUCIARY_ADOPTION_BASE_CHANCE: f64 = 0.06;
/// Highest chance an AI checking bank enables fiduciary credit on an evaluation day.
pub const FINANCE_FIDUCIARY_ADOPTION_MAX_CHANCE: f64 = 0.25;
/// Days between AI checking-bank reserve-target reviews.
pub const FINANCE_RESERVE_TARGET_REVIEW_DAYS: u32 = 10;
/// Maximum change in a checking bank's target reserve ratio per review.
pub const FINANCE_RESERVE_TARGET_MAX_STEP: f64 = 0.05;
/// Risk margin above the reserve floor for the most aggressive checking bank.
pub const FINANCE_RESERVE_MARGIN_AGGRESSIVE: f64 = 0.05;
/// Risk margin above the reserve floor for a neutral checking bank.
pub const FINANCE_RESERVE_MARGIN_NEUTRAL: f64 = 0.18;
/// Risk margin above the reserve floor for the most cautious checking bank.
pub const FINANCE_RESERVE_MARGIN_CAUTIOUS: f64 = 0.35;
/// Daily fiduciary lending growth limit as a share of positive bank equity.
pub const FINANCE_FIDUCIARY_DAILY_EQUITY_GROWTH_RATIO: f64 = 0.25;
/// Daily fiduciary lending growth limit as a share of reserve liabilities.
pub const FINANCE_FIDUCIARY_DAILY_LIABILITY_GROWTH_RATIO: f64 = 0.10;
/// Maximum fiduciary exposure to a single borrower as a share of positive bank equity.
pub const FINANCE_FIDUCIARY_SINGLE_BORROWER_EQUITY_RATIO: f64 = 0.25;
/// Maximum countercyclical capital buffer added when money grows faster than trade.
pub const FINANCE_COUNTERCYCLICAL_BUFFER_MAX: f64 = 0.05;
/// Maximum daily change in the countercyclical capital buffer.
pub const FINANCE_COUNTERCYCLICAL_BUFFER_STEP: f64 = 0.001;
/// Extra capital ratio above the minimum required before a fiduciary bank pays owner distributions.
pub const FINANCE_FIDUCIARY_CAPITAL_PAYOUT_BUFFER: f64 = 0.03;
/// Daily operating spread added above deposit rate for checking-bank loan pricing.
pub const FINANCE_FIDUCIARY_OPERATING_SPREAD: f64 = 0.0006;
/// Minimum spread of loan rate above deposit rate for checking banks.
pub const FINANCE_FIDUCIARY_MIN_LOAN_SPREAD: f64 = 0.0004;
/// Maximum daily outflow premium added to loan rate when deposits flow out.
pub const FINANCE_FIDUCIARY_OUTFLOW_PREMIUM_MAX: f64 = 0.0008;
/// Base daily risk premium added to checking-bank loan rate.
pub const FINANCE_FIDUCIARY_BASE_RISK_PREMIUM: f64 = 0.0004;
/// Multiplier applied to 90-day average daily default ratio in loan pricing.
pub const FINANCE_FIDUCIARY_DEFAULT_RISK_MULT: f64 = 2.0;
/// Cap on the default-driven risk premium in daily loan pricing.
pub const FINANCE_FIDUCIARY_DEFAULT_RISK_CAP: f64 = 0.002;
/// Maximum extra daily risk premium when capital is near its minimum.
pub const FINANCE_FIDUCIARY_CAPITAL_RISK_PREMIUM_MAX: f64 = 0.0008;
/// Consecutive days below the reserve floor before a fiduciary bank enters watched status.
pub const FINANCE_FIDUCIARY_FLOOR_WATCH_DAYS: u32 = 10;
/// Share of excess free coin above target reserves a fiduciary bank may voluntarily destroy each day to retire uncovered fiduciary credit.
pub const FINANCE_FIDUCIARY_VOLUNTARY_RETIRE_SHARE: f64 = 0.25;

/// Tunables for banking and the finance modules.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FinanceConfig {
    /// Shortest sale window, in days, before unsold defaulted loans of a failed bank may be forgiven.
    pub failed_bank_loan_sale_days: u32,
    /// Days of finance history kept for the Finance screen, at most 200.
    pub history_days: u32,
    /// Weight of demand in a finance-module adoption score.
    pub adoption_demand_weight: f64,
    /// Weight of profit in a finance-module adoption score.
    pub adoption_profit_weight: f64,
    /// Weight of personality in a finance-module adoption score.
    pub adoption_personality_weight: f64,
    /// Weight of fit in a finance-module adoption score.
    pub adoption_fit_weight: f64,
    /// Base chance an AI firm adds a finance module on an evaluation day.
    pub adoption_base_chance: f64,
    /// Highest chance an AI firm adds a finance module on an evaluation day.
    pub adoption_max_chance: f64,
    /// Factor applied to the adoption chance for each finance module the firm already holds.
    pub adoption_module_decay: f64,
    /// Base chance an AI firm winds down a finance module on an evaluation day.
    pub drop_base_chance: f64,
    /// Highest chance an AI firm winds down a finance module on an evaluation day.
    pub drop_max_chance: f64,
    /// Days between finance-module adoption and drop evaluations.
    pub evaluation_days: u32,
    /// Youngest age, in days, at which a firm may add a finance module.
    pub adoption_min_age_days: u32,
    /// Youngest age, in days, at which a finance module may be wound down.
    pub drop_min_age_days: u32,
    /// Days of expected labor counted in a new finance firm's startup capital.
    pub startup_labor_days: f64,
    /// Clerical work needed to set up a new finance module.
    pub setup_clerical: f64,
    /// Share of an issuer's outstanding shares a neutral mutual fund may own.
    pub fund_ownership_limit: f64,
    /// Performing-loan sale price, as a share of principal, when a failed bank sells loans.
    pub performing_loan_sale_ratio: f64,
    /// Defaulted-loan sale price, as a share of carrying value, when a failed bank sells loans.
    pub defaulted_loan_sale_ratio: f64,
    /// Minimum personality aggression, in 0..=1, at which a bank may move money between its own bank books.
    pub book_transfer_aggression: f64,
    /// Arrears share at or above which automatic player banking treats a savings bank as troubled.
    pub troubled_arrears_ratio: f64,
    /// Firm coin must be at least this multiple of the median live firm's coin to add a bank.
    pub adoption_min_wealth_ratio: f64,
    /// Days of daily upkeep the firm must hold as spare capital to add a bank.
    pub adoption_capital_days: f64,
    /// Bank-count scale in the saturation term.
    pub adoption_saturation_banks: f64,
    /// Consecutive days deposits and loans may stay tiny before a drop is considered.
    pub drop_tiny_days: u32,
    /// Book below this multiple of one day of upkeep counts as tiny.
    pub drop_tiny_upkeep_ratio: f64,
    /// Multiplier applied to loan sale prices after the first sale window.
    pub closing_deeper_discount_ratio: f64,
    /// Share of liquid wealth pops and firms target in checking before any finance tech adds to it.
    pub checking_target_base: f64,
    /// Share of liquid wealth added to the checking target for each known banking or finance tech.
    pub checking_target_per_tech: f64,
    /// Highest share of liquid wealth pops and firms target in checking.
    pub checking_target_cap: f64,
    /// Allowed deviation from the checking target, as a share of liquid wealth, before rebalancing.
    pub checking_target_hysteresis: f64,
    /// Share of a checking bank's required reserves that may be missing before automatic depositors treat it as troubled.
    pub checking_trouble_shortfall_ratio: f64,
    /// Base chance an AI checking bank enables fiduciary credit on an evaluation day.
    pub fiduciary_adoption_base_chance: f64,
    /// Highest chance an AI checking bank enables fiduciary credit on an evaluation day.
    pub fiduciary_adoption_max_chance: f64,
    /// Days between AI checking-bank reserve-target reviews.
    pub reserve_target_review_days: u32,
    /// Maximum change in a checking bank's target reserve ratio per review.
    pub reserve_target_max_step: f64,
    /// Risk margin above the reserve floor for the most aggressive checking bank.
    pub reserve_margin_aggressive: f64,
    /// Risk margin above the reserve floor for a neutral checking bank.
    pub reserve_margin_neutral: f64,
    /// Risk margin above the reserve floor for the most cautious checking bank.
    pub reserve_margin_cautious: f64,
    /// Daily fiduciary lending growth limit as a share of positive bank equity.
    pub fiduciary_daily_equity_growth_ratio: f64,
    /// Daily fiduciary lending growth limit as a share of reserve liabilities.
    pub fiduciary_daily_liability_growth_ratio: f64,
    /// Maximum fiduciary exposure to a single borrower as a share of positive bank equity.
    pub fiduciary_single_borrower_equity_ratio: f64,
    /// Maximum countercyclical capital buffer added when money grows faster than trade.
    pub countercyclical_buffer_max: f64,
    /// Maximum daily change in the countercyclical capital buffer.
    pub countercyclical_buffer_step: f64,
    /// Extra capital ratio above the minimum required before a fiduciary bank pays owner distributions.
    pub fiduciary_capital_payout_buffer: f64,
    /// Daily operating spread added above deposit rate for checking-bank loan pricing.
    pub fiduciary_operating_spread: f64,
    /// Minimum spread of loan rate above deposit rate for checking banks.
    pub fiduciary_min_loan_spread: f64,
    /// Maximum daily outflow premium added to loan rate when deposits flow out.
    pub fiduciary_outflow_premium_max: f64,
    /// Base daily risk premium added to checking-bank loan rate.
    pub fiduciary_base_risk_premium: f64,
    /// Multiplier applied to 90-day average daily default ratio in loan pricing.
    pub fiduciary_default_risk_mult: f64,
    /// Cap on the default-driven risk premium in daily loan pricing.
    pub fiduciary_default_risk_cap: f64,
    /// Maximum extra daily risk premium when capital is near its minimum.
    pub fiduciary_capital_risk_premium_max: f64,
    /// Consecutive days below the reserve floor before a fiduciary bank enters watched status.
    pub fiduciary_floor_watch_days: u32,
    /// Share of excess free coin above target reserves a fiduciary bank may voluntarily destroy each day to retire uncovered fiduciary credit.
    pub fiduciary_voluntary_retire_share: f64,
}

impl Default for FinanceConfig {
    fn default() -> Self {
        Self {
            failed_bank_loan_sale_days: FINANCE_FAILED_BANK_LOAN_SALE_DAYS,
            history_days: FINANCE_HISTORY_DAYS,
            adoption_demand_weight: FINANCE_ADOPTION_DEMAND_WEIGHT,
            adoption_profit_weight: FINANCE_ADOPTION_PROFIT_WEIGHT,
            adoption_personality_weight: FINANCE_ADOPTION_PERSONALITY_WEIGHT,
            adoption_fit_weight: FINANCE_ADOPTION_FIT_WEIGHT,
            adoption_base_chance: FINANCE_ADOPTION_BASE_CHANCE,
            adoption_max_chance: FINANCE_ADOPTION_MAX_CHANCE,
            adoption_module_decay: FINANCE_ADOPTION_MODULE_DECAY,
            drop_base_chance: FINANCE_DROP_BASE_CHANCE,
            drop_max_chance: FINANCE_DROP_MAX_CHANCE,
            evaluation_days: FINANCE_EVALUATION_DAYS,
            adoption_min_age_days: FINANCE_ADOPTION_MIN_AGE_DAYS,
            drop_min_age_days: FINANCE_DROP_MIN_AGE_DAYS,
            startup_labor_days: FINANCE_STARTUP_LABOR_DAYS,
            setup_clerical: FINANCE_SETUP_CLERICAL,
            fund_ownership_limit: FINANCE_FUND_OWNERSHIP_LIMIT,
            performing_loan_sale_ratio: FINANCE_PERFORMING_LOAN_SALE_RATIO,
            defaulted_loan_sale_ratio: FINANCE_DEFAULTED_LOAN_SALE_RATIO,
            book_transfer_aggression: FINANCE_BOOK_TRANSFER_AGGRESSION,
            troubled_arrears_ratio: FINANCE_TROUBLED_ARREARS_RATIO,
            adoption_min_wealth_ratio: FINANCE_ADOPTION_MIN_WEALTH_RATIO,
            adoption_capital_days: FINANCE_ADOPTION_CAPITAL_DAYS,
            adoption_saturation_banks: FINANCE_ADOPTION_SATURATION_BANKS,
            drop_tiny_days: FINANCE_DROP_TINY_DAYS,
            drop_tiny_upkeep_ratio: FINANCE_DROP_TINY_UPKEEP_RATIO,
            closing_deeper_discount_ratio: FINANCE_CLOSING_DEEPER_DISCOUNT_RATIO,
            checking_target_base: 0.10,
            checking_target_per_tech: 0.05,
            checking_target_cap: 0.50,
            checking_target_hysteresis: 0.025,
            checking_trouble_shortfall_ratio: FINANCE_CHECKING_TROUBLE_SHORTFALL_RATIO,
            fiduciary_adoption_base_chance: FINANCE_FIDUCIARY_ADOPTION_BASE_CHANCE,
            fiduciary_adoption_max_chance: FINANCE_FIDUCIARY_ADOPTION_MAX_CHANCE,
            reserve_target_review_days: FINANCE_RESERVE_TARGET_REVIEW_DAYS,
            reserve_target_max_step: FINANCE_RESERVE_TARGET_MAX_STEP,
            reserve_margin_aggressive: FINANCE_RESERVE_MARGIN_AGGRESSIVE,
            reserve_margin_neutral: FINANCE_RESERVE_MARGIN_NEUTRAL,
            reserve_margin_cautious: FINANCE_RESERVE_MARGIN_CAUTIOUS,
            fiduciary_daily_equity_growth_ratio: FINANCE_FIDUCIARY_DAILY_EQUITY_GROWTH_RATIO,
            fiduciary_daily_liability_growth_ratio: FINANCE_FIDUCIARY_DAILY_LIABILITY_GROWTH_RATIO,
            fiduciary_single_borrower_equity_ratio: FINANCE_FIDUCIARY_SINGLE_BORROWER_EQUITY_RATIO,
            countercyclical_buffer_max: FINANCE_COUNTERCYCLICAL_BUFFER_MAX,
            countercyclical_buffer_step: FINANCE_COUNTERCYCLICAL_BUFFER_STEP,
            fiduciary_capital_payout_buffer: FINANCE_FIDUCIARY_CAPITAL_PAYOUT_BUFFER,
            fiduciary_operating_spread: FINANCE_FIDUCIARY_OPERATING_SPREAD,
            fiduciary_min_loan_spread: FINANCE_FIDUCIARY_MIN_LOAN_SPREAD,
            fiduciary_outflow_premium_max: FINANCE_FIDUCIARY_OUTFLOW_PREMIUM_MAX,
            fiduciary_base_risk_premium: FINANCE_FIDUCIARY_BASE_RISK_PREMIUM,
            fiduciary_default_risk_mult: FINANCE_FIDUCIARY_DEFAULT_RISK_MULT,
            fiduciary_default_risk_cap: FINANCE_FIDUCIARY_DEFAULT_RISK_CAP,
            fiduciary_capital_risk_premium_max: FINANCE_FIDUCIARY_CAPITAL_RISK_PREMIUM_MAX,
            fiduciary_floor_watch_days: FINANCE_FIDUCIARY_FLOOR_WATCH_DAYS,
            fiduciary_voluntary_retire_share: FINANCE_FIDUCIARY_VOLUNTARY_RETIRE_SHARE,
        }
    }
}

impl FinanceConfig {
    /// # Checking Target Share
    ///
    /// Takes the number of banking and finance techs known to an actor's
    /// society and the actor. Returns the base checking share plus the
    /// per-tech step for each tech, limited to the cap and to 0..=1.
    pub fn checking_target_share(&self, tech_count: usize) -> f64 {
        let cap = self.checking_target_cap.clamp(0.0, 1.0);
        (self.checking_target_base + self.checking_target_per_tech * tech_count as f64).clamp(0.0, cap)
    }

    /// # Checking Adjustment
    ///
    /// Takes an actor's liquid wealth, its checking balance, and its target
    /// share. Returns zero while the checking balance is within the
    /// hysteresis band; otherwise returns the amount needed to reach the
    /// target, positive for a deposit and negative for a withdrawal.
    pub fn checking_adjustment(&self, liquid: f64, checking: f64, target: f64) -> f64 {
        if !(liquid.is_finite() && liquid > 0.0) {
            return 0.0;
        }
        let diff = liquid * target - checking;
        if diff.abs() <= liquid * self.checking_target_hysteresis {
            0.0
        } else {
            diff
        }
    }

    /// # Validate
    ///
    /// Checks finance tunables. Days must be at least 1, history at most 200,
    /// chances and ratios in 0..=1, and weights and work amounts finite and
    /// not negative. Adds each failure to [problems].
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        if self.failed_bank_loan_sale_days == 0 {
            problems.push("finance.failed_bank_loan_sale_days must be at least 1".into());
        }
        if self.history_days == 0 || self.history_days > FINANCE_HISTORY_DAYS_MAX {
            problems.push("finance.history_days must be in 1..=200".into());
        }
        if self.drop_tiny_days == 0 {
            problems.push("finance.drop_tiny_days must be at least 1".into());
        }
        for (name, val) in [
            ("finance.adoption_min_wealth_ratio", self.adoption_min_wealth_ratio),
            ("finance.adoption_capital_days", self.adoption_capital_days),
            ("finance.adoption_saturation_banks", self.adoption_saturation_banks),
            ("finance.drop_tiny_upkeep_ratio", self.drop_tiny_upkeep_ratio),
        ] {
            if !val.is_finite() || val < 0.0 {
                problems.push(format!("{name} must be finite and >= 0"));
            }
        }
        if self.evaluation_days == 0 {
            problems.push("finance.evaluation_days must be at least 1".into());
        }
        if self.reserve_target_review_days == 0 {
            problems.push("finance.reserve_target_review_days must be at least 1".into());
        }
        if self.fiduciary_floor_watch_days == 0 {
            problems.push("finance.fiduciary_floor_watch_days must be at least 1".into());
        }
        for (name, val) in [
            ("finance.adoption_base_chance", self.adoption_base_chance),
            ("finance.adoption_max_chance", self.adoption_max_chance),
            ("finance.adoption_module_decay", self.adoption_module_decay),
            ("finance.drop_base_chance", self.drop_base_chance),
            ("finance.drop_max_chance", self.drop_max_chance),
            ("finance.fund_ownership_limit", self.fund_ownership_limit),
            ("finance.performing_loan_sale_ratio", self.performing_loan_sale_ratio),
            ("finance.defaulted_loan_sale_ratio", self.defaulted_loan_sale_ratio),
            ("finance.book_transfer_aggression", self.book_transfer_aggression),
            ("finance.troubled_arrears_ratio", self.troubled_arrears_ratio),
            ("finance.checking_target_base", self.checking_target_base),
            ("finance.checking_target_per_tech", self.checking_target_per_tech),
            ("finance.checking_target_cap", self.checking_target_cap),
            ("finance.checking_target_hysteresis", self.checking_target_hysteresis),
            ("finance.checking_trouble_shortfall_ratio", self.checking_trouble_shortfall_ratio),
            ("finance.fiduciary_adoption_base_chance", self.fiduciary_adoption_base_chance),
            ("finance.fiduciary_adoption_max_chance", self.fiduciary_adoption_max_chance),
            ("finance.reserve_target_max_step", self.reserve_target_max_step),
            ("finance.reserve_margin_aggressive", self.reserve_margin_aggressive),
            ("finance.reserve_margin_neutral", self.reserve_margin_neutral),
            ("finance.reserve_margin_cautious", self.reserve_margin_cautious),
            ("finance.fiduciary_daily_equity_growth_ratio", self.fiduciary_daily_equity_growth_ratio),
            ("finance.fiduciary_daily_liability_growth_ratio", self.fiduciary_daily_liability_growth_ratio),
            ("finance.fiduciary_single_borrower_equity_ratio", self.fiduciary_single_borrower_equity_ratio),
            ("finance.countercyclical_buffer_max", self.countercyclical_buffer_max),
            ("finance.countercyclical_buffer_step", self.countercyclical_buffer_step),
            ("finance.fiduciary_capital_payout_buffer", self.fiduciary_capital_payout_buffer),
            ("finance.fiduciary_voluntary_retire_share", self.fiduciary_voluntary_retire_share),
        ] {
            if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                problems.push(format!("{name} must be in 0..=1"));
            }
        }
        if self.checking_target_base > self.checking_target_cap {
            problems.push("finance.checking_target_base must not exceed finance.checking_target_cap".into());
        }
        for (name, val) in [
            ("finance.adoption_demand_weight", self.adoption_demand_weight),
            ("finance.adoption_profit_weight", self.adoption_profit_weight),
            ("finance.adoption_personality_weight", self.adoption_personality_weight),
            ("finance.adoption_fit_weight", self.adoption_fit_weight),
            ("finance.startup_labor_days", self.startup_labor_days),
            ("finance.setup_clerical", self.setup_clerical),
        ] {
            if !val.is_finite() || val < 0.0 {
                problems.push(format!("{name} must be finite and >= 0"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::config::GameConfig;

    #[test]
    fn finance_defaults_load_and_override() {
        let cfg = GameConfig::load_from_toml("").expect("empty config");
        assert_eq!(cfg.finance, FinanceConfig::default());
        assert_eq!(cfg.finance.failed_bank_loan_sale_days, 5);
        assert_eq!(cfg.finance.history_days, 200);
        let cfg = GameConfig::load_from_toml("[finance]\nfailed_bank_loan_sale_days = 7\n").expect("override");
        assert_eq!(cfg.finance.failed_bank_loan_sale_days, 7);
        assert_eq!(cfg.finance.history_days, 200);
        let err = GameConfig::load_from_toml("[finance]\nhistory_days = 201\n").expect_err("history bound");
        assert!(err.to_string().contains("finance.history_days"));
    }
}
