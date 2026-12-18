//! Extra Pop methods and line-value helpers.
//!
//! The second impl Pop and related free functions.
//! Split from pop.rs.

use super::Pop;
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::process::Process;
use crate::game::job::JobLine;

impl Pop {
    /// # Idle Shares
    ///
    /// Whether this pop's craft time and labor time are 0.
    ///
    /// `line` and `process` are the line being judged, counted once. A job
    /// line whose process is not loaded adds no time. Returns whether craft
    /// time is 0, then whether labor time is 0.
    fn idle_shares(&self, factuals: &Factuals, line: &JobLine, process: &Process) -> (bool, bool) {
        let mut craft = 0.0;
        let mut labor = 0.0;
        for existing in &self.job.lines {
            if std::ptr::eq(existing, line) {
                continue;
            }
            let Some(found) = factuals.get_process(existing.process) else {
                continue;
            };
            let time = line_time(existing.target, found.required_time());
            if found.is_labor() {
                labor += time;
            } else {
                craft += time;
            }
        }
        let mine = line_time(line.target, process.required_time());
        if process.is_labor() {
            labor += mine;
        } else {
            craft += mine;
        }
        (craft <= 0.0, labor <= 0.0)
    }
}

/// # Rise Or Step Down
///
/// Moves `held` toward `goal`.
///
/// A hold below `goal` becomes `goal`. A hold above `goal` falls by
/// `step` and not past `goal`. Returns the new hold.
fn rise_or_step_down(held: f64, goal: f64, step: f64) -> f64 {
    debug_assert!(held.is_finite() && held >= 0.0);
    debug_assert!(goal.is_finite() && goal >= 0.0);
    debug_assert!(step.is_finite() && step >= 0.0);
    if held < goal { goal } else { (held - step).max(goal) }
}
