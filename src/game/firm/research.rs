//! Firm research budget and target selection.
//!
//! Split from mod.rs.

use super::Firm;
use crate::game::factuals::Factuals;

impl Firm {
    pub fn research_targets(&self, factuals: &Factuals, market: &crate::game::techtree::TechState) -> Vec<usize> {
        let mut categories: Vec<String> = Vec::new();
        for line in self.production_lines() {
            let Some(process) = factuals.get_process(line.process) else { continue };
            for tag in &process.categories {
                if !categories.contains(tag) {
                    categories.push(tag.clone());
                }
            }
        }
        factuals.tech_tree.research_targets(&categories, &[&self.tech, market], self.research_focus)
    }

    /// # Grow Research Budget
    ///
    /// Adds [`crate::game::personality::RESEARCH_GOAL_SHARE`] of
    /// [`Self::profit_surplus`], the firm's average profit at least 0, to
    /// [`Self::research_budget`]. A research goal calls it once when
    /// picked, so each pick adds another share. Returns the coin added.
    pub fn grow_research_budget(&mut self) -> f64 {
        let added = crate::game::personality::RESEARCH_GOAL_SHARE * self.profit_surplus();
        self.research_budget += added;
        added
    }

    /// # Hold Research Budget
    ///
    /// Shrinks [`Self::research_budget`] only when the firm cannot carry it,
    /// and holds it otherwise.
    ///
    /// A starving firm, see [`Self::starve_days`], halves it each day it
    /// starves. A firm whose average profit, [`Self::profit_avg`], is under
    /// 0 cuts it by that loss, to at least 0, since research is one of the
    /// costs in that figure. Any other firm keeps it as it is. It never grows
    /// here, see [`Self::grow_research_budget`]. A budget under a
    /// billionth is cleared.
    pub fn hold_research_budget(&mut self) {
        if self.research_budget <= 0.0 {
            return;
        }
        if self.starve_days > 0 {
            self.research_budget *= 0.5;
        } else if let Some(average) = self.profit_avg.filter(|average| *average < 0.0) {
            self.research_budget = (self.research_budget + average).max(0.0);
        }
        if self.research_budget < 1e-9 {
            self.research_budget = 0.0;
        }
    }

}
