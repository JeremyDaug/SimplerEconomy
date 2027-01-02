//! Firm production line accessors.
//!
//! Split from mod.rs.

use super::Firm;
use crate::game::econ_module::ProductionLine;

impl Firm {
    pub fn production_lines(&self) -> impl Iterator<Item = &ProductionLine> + Clone + '_ {
        self.econ_modules.iter().filter_map(|module| match module {
            crate::game::econ_module::EconomicModule::Production(line) => Some(line),
            _ => None,
        })
    }

    /// # Production Lines Mutable
    ///
    /// Mutable form of [`Self::production_lines`], in the same order.
    pub fn production_lines_mut(&mut self) -> impl Iterator<Item = &mut ProductionLine> + '_ {
        self.econ_modules.iter_mut().filter_map(|module| match module {
            crate::game::econ_module::EconomicModule::Production(line) => Some(line),
            _ => None,
        })
    }

    /// # Production Line Count
    ///
    /// How many production lines this firm runs.
    pub fn production_line_count(&self) -> usize {
        self.production_lines().count()
    }

    /// # Has Production Lines
    ///
    /// Whether this firm runs at least one production line.
    pub fn has_production_lines(&self) -> bool {
        self.production_lines().next().is_some()
    }

    /// # Get Production Line
    ///
    /// The line at index `at` in line order, or `None` past the last.
    pub fn get_production_line(&self, at: usize) -> Option<&ProductionLine> {
        self.production_lines().nth(at)
    }

    /// # Get Production Line Mutable
    ///
    /// Mutable form of [`Self::get_production_line`].
    pub fn get_production_line_mut(&mut self, at: usize) -> Option<&mut ProductionLine> {
        self.production_lines_mut().nth(at)
    }

    /// # Production Line At
    ///
    /// The line at index `at` in line order. Panics past the last line, like
    /// indexing. See [`Self::get_production_line`] for the checked form.
    pub fn production_line_at(&self, at: usize) -> &ProductionLine {
        self.get_production_line(at).expect("production line index in range")
    }

    /// # Production Line At Mutable
    ///
    /// Mutable form of [`Self::production_line_at`]. Panics past the last line.
    pub fn production_line_at_mut(&mut self, at: usize) -> &mut ProductionLine {
        self.get_production_line_mut(at).expect("production line index in range")
    }

    /// # First Production Line
    ///
    /// The firm's first line, the one it must fund before any other, if any.
    pub fn first_production_line(&self) -> Option<&ProductionLine> {
        self.production_lines().next()
    }

    /// # First Production Line Mutable
    ///
    /// Mutable form of [`Self::first_production_line`].
    pub fn first_production_line_mut(&mut self) -> Option<&mut ProductionLine> {
        self.production_lines_mut().next()
    }

    /// # Add Production Line
    ///
    /// Appends `line` as the firm's last line, as a
    /// [`crate::game::econ_module::EconomicModule::Production`] module. Returns
    /// nothing.
    pub fn add_production_line(&mut self, line: ProductionLine) {
        let module = crate::game::econ_module::EconomicModule::new_production(line);
        let _ = crate::game::econ_module::try_add_module(self, module);
    }

    /// # Remove Production Line
    ///
    /// Takes the line at index `at` out of the firm and returns it. Later lines
    /// move down an index. Panics past the last line. Only the line module goes,
    /// the line's tallies on the firm stay for the caller to clear, see
    /// `Firm::remove_line`.

    /// # Move Production Line
    ///
    /// Moves the line at `from` to `to`. Other lines shift to fill the gap.
    /// Panics if either index is past the last line.
    pub fn move_production_line(&mut self, from: usize, to: usize) {
        if from == to { return; }
        let slots: Vec<usize> = self.econ_modules.iter().enumerate()
            .filter(|(_, m)| matches!(m, crate::game::econ_module::EconomicModule::Production(_)))
            .map(|(i, _)| i)
            .collect();
        let from_slot = slots[from];
        let to_slot = slots[to];
        let module = self.econ_modules.remove(from_slot);
        let insert_at = if from_slot < to_slot { to_slot } else { to_slot };
        self.econ_modules.insert(insert_at, module);
    }

    pub fn remove_production_line(&mut self, at: usize) -> ProductionLine {
        let slot = self
            .econ_modules
            .iter()
            .enumerate()
            .filter(|(_, module)| matches!(module, crate::game::econ_module::EconomicModule::Production(_)))
            .nth(at)
            .map(|(slot, _)| slot)
            .expect("production line index in range");
        match self.econ_modules.remove(slot) {
            crate::game::econ_module::EconomicModule::Production(line) => line,
            _ => unreachable!("slot holds a production module"),
        }
    }

    /// # Set Production Lines
    ///
    /// Replaces all of the firm's lines with `lines`, in order. The other
    /// modules keep their place and the new lines go after them.
    pub fn set_production_lines(&mut self, lines: Vec<ProductionLine>) {
        self.econ_modules.retain(|module| !matches!(module, crate::game::econ_module::EconomicModule::Production(_)));
        for line in lines {
            self.add_production_line(line);
        }
    }

    /// Shared reference to this firm's bank module, if any.
    pub fn bank(&self) -> Option<&crate::game::econ_module::Bank> {
        self.econ_modules.iter().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::Bank(b) => Some(b),
            _ => None,
        })
    }

    /// Mutable reference to this firm's bank module, if any.
    pub fn bank_mut(&mut self) -> Option<&mut crate::game::econ_module::Bank> {
        self.econ_modules.iter_mut().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::Bank(b) => Some(b),
            _ => None,
        })
    }

    /// # Checking Bank
    ///
    /// Shared reference to this firm's checking bank module, if any.
    pub fn checking_bank(&self) -> Option<&crate::game::econ_module::CheckingBank> {
        self.econ_modules.iter().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::CheckingBank(cb) => Some(cb),
            _ => None,
        })
    }

    /// # Checking Bank Mut
    ///
    /// Mutable reference to this firm's checking bank module, if any.
    pub fn checking_bank_mut(&mut self) -> Option<&mut crate::game::econ_module::CheckingBank> {
        self.econ_modules.iter_mut().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::CheckingBank(cb) => Some(cb),
            _ => None,
        })
    }

}
