//! Shared labor allocation for finance modules.

/// # Allocate Finance Labor
///
/// Splits [available] labor, clerical or managerial work, across module
/// [needs] in proportion to each need.
///
/// A need that is not finite or is negative counts as 0. When the needs sum
/// to at most [available], each module receives its need and the rest stays
/// unused, which is the carried fraction. When the needs sum to more than
/// [available], each module receives [available] times its need over that
/// sum. With one claimant this is the smaller of the available labor and
/// that claimant's need.
///
/// Returns the amount given to each module, in the same order as [needs],
/// and the unused remainder.
pub fn allocate_finance_labor(available: f64, needs: &[f64]) -> (Vec<f64>, f64) {
    let pool = if available.is_finite() { available.max(0.0) } else { 0.0 };
    let cleaned: Vec<f64> = needs
        .iter()
        .map(|need| if need.is_finite() { need.max(0.0) } else { 0.0 })
        .collect();
    let total: f64 = cleaned.iter().sum();
    if total <= 0.0 {
        return (vec![0.0; cleaned.len()], pool);
    }
    if total <= pool {
        let given = cleaned;
        let used: f64 = given.iter().sum();
        return (given, (pool - used).max(0.0));
    }
    let given: Vec<f64> = cleaned.iter().map(|need| pool * need / total).collect();
    (given, 0.0)
}

#[cfg(test)]
mod tests {
    use super::allocate_finance_labor;

    #[test]
    fn one_claimant_matches_taking_the_smaller_amount() {
        let (given, rest) = allocate_finance_labor(3.0, &[1.25]);
        assert_eq!(given, vec![1.25]);
        assert!((rest - 1.75).abs() < 1e-12);
        let (given, rest) = allocate_finance_labor(0.4, &[1.25]);
        assert!((given[0] - 0.4).abs() < 1e-12);
        assert_eq!(rest, 0.0);
    }

    #[test]
    fn several_claimants_share_in_proportion_to_need() {
        let (given, rest) = allocate_finance_labor(3.0, &[1.0, 2.0]);
        assert!((given[0] - 1.0).abs() < 1e-12);
        assert!((given[1] - 2.0).abs() < 1e-12);
        assert_eq!(rest, 0.0);
        let (given, rest) = allocate_finance_labor(6.0, &[1.0, 2.0]);
        assert_eq!(given, vec![1.0, 2.0]);
        assert!((rest - 3.0).abs() < 1e-12);
    }
}
