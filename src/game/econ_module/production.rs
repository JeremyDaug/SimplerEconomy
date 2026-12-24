//! The production line: a firm's own making, as an economic module.
//!
//! A [`ProductionLine`] is one process a firm runs every day. A firm with
//! three lines carries three [`super::EconomicModule::Production`] modules in
//! `Firm.econ_modules`, beside any merchant, border merchant or bank module, so
//! one firm can mix activities. The firm reads them in the order they sit in
//! `econ_modules`: line index `n` means the `n`-th production module, see
//! [`crate::game::firm::Firm::production_line_at`].
//!
//! # What the module owns
//!
//! The module is the line's *books*: its process, its target, the optional
//! inputs it may draw, and the runs it attempted and finished today. The day's
//! work is not in the module hooks. The firm plans, buys for and runs its lines
//! itself, see [`crate::game::firm::Firm::planning`] and
//! [`crate::game::firm::Firm::produce`], and the lines' profit, idle and loss
//! tallies stay on the firm, keyed by process. So a line takes no part in the
//! domestic market phase, see [`super::EconomicModule::trades_on_market`].
//!
//! # Life
//!
//! A line never closes through the module hooks: it stays active until the firm
//! drops it, see `Firm::remove_line`, on the firm's own idle and loss rules,
//! `Firm::should_close_line`. A firm is therefore alive while it has a line or any other
//! active module, see [`crate::game::firm::Firm::review_econ_modules`].
//!
//! # Liquidity
//!
//! A line asks for no reserve through [`ProductionLine::reserve_need`]. A firm's
//! working capital for its lines is [`crate::game::firm::Firm::reserve_target`],
//! kept by the firm's own planning, and the modules' reserve,
//! [`crate::game::firm::Firm::econ_reserve_need`], is added for the other
//! modules only, so no coin is held back twice.

/// # Production Line
///
/// One process a firm runs every day, and what the firm keeps on it. Also
/// exported as `crate::game::firm::ProductionLine`.
#[derive(Debug, Clone)]
pub struct ProductionLine {
    pub process: usize,
    /// Iterations sought. `None` means as many as inputs allow.
    pub target: Option<f64>,
    /// Optional inputs the line is allowed to draw.
    pub inputs: Vec<usize>,
    /// Iterations this line was asked to run today.
    ///
    /// [`crate::game::firm::Firm::produce`] writes this before the run.
    pub attempted: f64,
    /// Iterations this line finished today.
    ///
    /// [`crate::game::firm::Firm::produce`] writes this from the process result.
    pub completed: f64,
}

impl ProductionLine {
    /// # Should Close
    ///
    /// Whether the module hooks would shut this line down. Takes nothing. Always
    /// false: the firm drops a line itself, see the module docs.
    pub fn should_close(&self) -> bool {
        false
    }

    /// # Reserve Need
    ///
    /// Working capital the line asks the host to hold back. Takes nothing.
    /// Always 0, because the firm's own `reserve_target` covers its lines, see
    /// the module docs.
    pub fn reserve_need(&self) -> f64 {
        0.0
    }

    /// # Summary
    ///
    /// One line on the line's state, for logs and the visualizer: its process,
    /// target, and what it attempted and finished today.
    pub fn summary(&self) -> String {
        let target = self.target.map_or_else(|| "open".to_string(), |target| format!("{target:.2}"));
        format!(
            "process {}, target {}, attempted {:.2}, completed {:.2}, {} optional inputs",
            self.process,
            target,
            self.attempted,
            self.completed,
            self.inputs.len(),
        )
    }
}
