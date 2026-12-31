use crate::game::util::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::game::factuals::Factuals;
use crate::game::good::{Good, TIME};
use crate::game::household::HouseholdTarget;

pub use crate::game::effects::ProcessEffect;

/// # Process
///
/// Proccesses are how one set of goods is transformed into another set of goods.
///
/// It has a list of inputs and separate list of outputs to keep things simple.
///
/// ## Current Logical Restrictions
///
/// 1. No process can have more than one of the same good as an input, this keeps
/// things simple, allowing us to skip dealing with balancing inputs. A bucket
/// slot, see [`ProcessInput::bucket`], counts each of its member goods, so
/// two slots never share a good.
#[derive(Debug, Clone)]
pub struct Process {
    /// The Unique Id of the Process.
    pub id: usize,
    /// Name of the process, should be unique.
    pub name: String,
    /// The Inputs of the process.
    pub inputs: Vec<ProcessInput>,
    /// The outputs of the process.
    pub outputs: Vec<ProcessOutput>,
    /// Effects created by this process on top of good outputs.
    pub effects: Vec<ProcessEffect>,
    /// The technology that unlockes the process.
    pub tech_source: usize,
    /// The complexity of the process, used for complexty cost
    /// calculations which adds management/organizational overhead to
    /// a job or firm which does the process.
    ///
    /// This can be thought of as a combo of internal friction and
    /// organizational complexity. Values < 1.0 lean toward
    /// cottage processes, values > 1.0 lean industrial processes.
    ///
    /// Defaults to 1.0. [`ProcessTag::Subsistence`], not complexity, marks
    /// a subsistence process.
    pub complexity: f64,
    pub process_tags: Vec<ProcessTag>,
    /// String tags that sort the process into industries, such as
    /// "smithing" or "tools". A completed run gives experience toward the
    /// techs that share one, see [`crate::game::techtree::TechTree::learn`].
    /// [`ProcessTag`] stays the fixed kind of process.
    pub categories: Vec<String>,
}

impl Process {
    /// # New
    ///
    /// Create a new process with the given id, name, and technology source.
    /// Inputs, outputs, and effects start empty. Complexity starts at 1.0.
    pub fn new(id: usize, name: impl Into<String>, tech_source: usize) -> Self {
        Process {
            id,
            name: name.into(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            effects: Vec::new(),
            tech_source,
            complexity: 1.0,
            process_tags: Vec::new(),
            categories: Vec::new(),
        }
    }

    /// # With Complexity
    ///
    /// Stores `complexity` on the process and returns it.
    ///
    /// # Asserts
    ///
    /// Complexity must be finite and > 0.
    pub fn with_complexity(mut self, complexity: f64) -> Self {
        debug_assert!(
            complexity > 0.0 && complexity.is_finite(),
            "complexity must be > 0"
        );
        self.complexity = complexity;
        self
    }

    /// # Is Subsistence
    ///
    /// Whether this process carries [`ProcessTag::Subsistence`].
    ///
    /// A subsistence process is an option a pop runs with its leftover
    /// time, see [`crate::game::pop::Pop::run_subsistence`]. Its time input
    /// is in household-days, see [`Self::time_scale`]. Returns that check.
    pub fn is_subsistence(&self) -> bool {
        self.process_tags
            .iter()
            .any(|tag| matches!(tag, ProcessTag::Subsistence))
    }

    /// # Time Scale
    ///
    /// Units of time one unit of this process's time input stands for.
    ///
    /// A subsistence process counts time in household-days, so one unit is
    /// [`Factuals::household_day`]. Any other process counts time in time
    /// units, so one unit is 1. Returns that scale.
    pub fn time_scale(&self, factuals: &Factuals) -> f64 {
        if self.is_subsistence() { factuals.household_day() } else { 1.0 }
    }

    /// # Is Labor
    ///
    /// Whether this process carries [`ProcessTag::Labor`].
    ///
    /// Returns that check.
    pub fn is_labor(&self) -> bool {
        self.process_tags
            .iter()
            .any(|tag| matches!(tag, ProcessTag::Labor))
    }

    /// # Is Craft
    ///
    /// Whether this process carries [`ProcessTag::Institution`].
    ///
    /// An institution process is special. Only an institution that lists
    /// it may run it.
    pub fn is_institution(&self) -> bool {
        self.process_tags
            .iter()
            .any(|tag| matches!(tag, ProcessTag::Institution))
    }

    /// Whether a pop can run this process as a cottage craft.
    ///
    /// A craft is not subsistence, see [`Self::is_subsistence`], and not
    /// [`Self::is_labor`] or [`ProcessTag::Industrial`], and it takes
    /// required time, see [`Self::required_time`], since a pop's own time is
    /// what a craft spends. Returns that check.
    pub fn is_craft(&self) -> bool {
        !self.is_subsistence()
            && !self.is_labor()
            && !self.process_tags.iter().any(|tag| matches!(tag, ProcessTag::Industrial))
            && self.required_time() > 0.0
    }

    /// # Is Craft In
    ///
    /// Whether a pop can run this process as a cottage craft in `factuals`.
    ///
    /// Like [`Self::is_craft`], but also recognizes crafts that spend labor
    /// goods convertible from [`TIME`], see [`Self::work_time`], and excludes
    /// [`Self::is_institution`]. Returns that check.
    pub fn is_craft_in(&self, factuals: &crate::game::factuals::Factuals) -> bool {
        !self.is_subsistence()
            && !self.is_labor()
            && !self.is_institution()
            && !self.process_tags.iter().any(|tag| matches!(tag, ProcessTag::Industrial))
            && self.work_time(factuals) > 0.0
    }

    /// # Required Time
    ///
    /// Required good [`TIME`] one iteration consumes.
    ///
    /// Optional time is left out. Returns the sum.
    pub fn required_time(&self) -> f64 {
        let time: f64 = self
            .inputs
            .iter()
            .filter(|input| input.good == TIME && !input.is_optional())
            .map(|input| input.amount)
            .sum();
        debug_assert!(time.is_finite() && time >= 0.0);
        time
    }

    /// # Self Supplies Labor
    ///
    /// Time per unit for labor good `good` when a pop supplies it from its own
    /// [`TIME`] instead of buying it.
    ///
    /// Processes that already take raw [`TIME`] keep their existing behavior
    /// and return `None`. Otherwise returns [`Factuals::labor_time_per_unit`].
    pub fn self_supplies_labor(&self, good: usize, factuals: &crate::game::factuals::Factuals) -> Option<f64> {
        if self.required_time() > 0.0 {
            return None;
        }
        factuals.labor_time_per_unit(good)
    }

    /// # Work Time
    ///
    /// Required [`TIME`] of one iteration, or—when the process takes no raw
    /// time—the time equivalent of its required labor-good inputs in `factuals`.
    ///
    /// Optional inputs and bucket slots are left out. Returns the sum.
    pub fn work_time(&self, factuals: &crate::game::factuals::Factuals) -> f64 {
        let raw = self.required_time();
        if raw > 0.0 {
            return raw;
        }
        let mut time = 0.0;
        for input in &self.inputs {
            if input.is_optional() || input.is_bucket() {
                continue;
            }
            if let Some(per_unit) = factuals.labor_time_per_unit(input.good) {
                time += input.amount * per_unit;
            }
        }
        debug_assert!(time.is_finite() && time >= 0.0);
        time
    }

    /// # Variable Goods
    ///
    /// Variable outputs of this process, excluding time.
    ///
    /// A fixed output is left out. Time is left out. Returns those good ids.
    pub fn variable_goods(&self) -> Vec<usize> {
        self.outputs
            .iter()
            .filter(|output| {
                debug_assert!(output.amount.is_finite() && output.amount > 0.0);
                !output.fixed && output.good != TIME
            })
            .map(|output| output.good)
            .collect()
    }

    /// AMV-out / AMV-in of one iteration at `price`. Optional and factor
    /// inputs are skipped. 1.0 if both sides are 0; output AMV if cost is 0.
    pub fn recipe_profit_ratio(&self, price: impl Fn(usize) -> f64) -> f64 {
        let mut cost = 0.0;
        for input in &self.inputs {
            if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                continue;
            }
            debug_assert!(input.amount.is_finite() && input.amount > 0.0);
            let priced = price(input.good);
            debug_assert!(priced.is_finite() && priced >= 0.0);
            cost += input.amount * priced;
        }
        let mut output = 0.0;
        for row in &self.outputs {
            debug_assert!(row.amount.is_finite() && row.amount > 0.0);
            let priced = price(row.good);
            debug_assert!(priced.is_finite() && priced >= 0.0);
            output += row.amount * priced;
        }
        if cost > 1e-12 { output / cost } else { output }
    }

    /// # With Input
    ///
    /// Add an input good to the process definition.
    ///
    pub fn with_input(mut self, input: ProcessInput) -> Self {
        self.inputs.push(input);
        self
    }

    /// # With Output
    ///
    /// Add an output good to the process definition.
    pub fn with_output(mut self, output: ProcessOutput) -> Self {
        self.outputs.push(output);
        self
    }

    /// # With Effect
    ///
    /// Add an extra effect this process produces when executed.
    pub fn with_effect(mut self, effect: ProcessEffect) -> Self {
        self.effects.push(effect);
        self
    }

    /// # Factors
    ///
    /// Gets the factor inputs of the process.
    pub fn factors(&self) -> Vec<ProcessInput> {
        self.inputs
            .iter()
            .filter(|input| matches!(input.input_type, InputType::Factor))
            .cloned()
            .collect()
    }

    /// # Requirements
    ///
    /// Gets the required inputs of the process.
    /// Excludes Factors.
    pub fn requirements(&self) -> Vec<ProcessInput> {
        self.inputs
            .iter()
            .filter(|input| !matches!(input.input_type, InputType::Factor) && !input.is_optional())
            .cloned()
            .collect()
    }

    /// # Optional Inputs
    ///
    /// Gets the optional inputs of the process, excluding factors.
    pub fn optional_inputs(&self) -> Vec<ProcessInput> {
        self.inputs
            .iter()
            .filter(|input| input.is_optional() && !matches!(input.input_type, InputType::Factor))
            .cloned()
            .collect()
    }

    /// # Listed Optionals
    ///
    /// The optional slots of this process that a line may draw, given the
    /// goods `listed` on that line.
    ///
    /// A slot is included when any of its members, see
    /// [`ProcessInput::members`], is in `listed`. Each slot appears once,
    /// in recipe order. Returns those slots.
    pub fn listed_optionals(&self, listed: &[usize]) -> Vec<&ProcessInput> {
        self.inputs
            .iter()
            .filter(|input| input.is_optional() && input.members().iter().any(|good| listed.contains(good)))
            .collect()
    }

    /// # Has Requirements
    ///
    /// Gets the required input goods of the process for quick validity checking.
    pub fn has_requirements(&self) -> HashMap<usize, f64> {
        self.requirements()
            .iter()
            .map(|input| (input.good, input.amount))
            .collect()
    }

    /// # Has Factors
    ///
    /// Gets a summary of factors needed for the process, a bool attached to them to define them as
    /// required or optional. (true is optional)
    pub fn has_factors(&self) -> HashMap<usize, bool> {
        self.factors()
            .iter()
            .map(|input| (input.good, input.is_optional()))
            .collect()
    }

    /// # Get Input
    ///
    /// Helper which gets the input slot that takes a specific good, any
    /// member of a bucket slot included, see [`ProcessInput::holds_good`].
    /// Returns None if no input uses that good.
    pub fn get_input(&self, good: usize) -> Option<&ProcessInput> {
        self.inputs.iter().find(|x| x.holds_good(good))
    }

    /// # Is Valid
    ///
    /// A helper function that checks if a process is valid, or more accurately if
    /// it's invalid.
    ///
    /// It checks for repeated goods as inputs, or if it has factors that bring input
    /// down to zero but have no fixed required inputs to keep the process from going
    /// infinitely.
    pub fn is_valid(&self) -> bool {
        // Duplicates across slots are allowed. A single bucket still cannot
        // list the same good twice, see [`ProcessInputFile::into_input`].
        // check for factors that reduce input to 0 without fixed required inputs.
        if !self.requirements().iter().any(|input| input.fixed) {
            // add up our input reduction factors.
            let mut input_mult: f64 = 1.0;
            for factor in self.factors() {
                // A bucket factor may reduce input by its strongest member.
                let most = factor.members().iter().map(|&good| factor.member_efficiency(good)).fold(1.0, f64::max);
                if let Some(effects) = factor.optional_effects() {
                    for effect in effects {
                        match effect {
                            InputEffect::Input(v) => input_mult -= v * most,
                            _ => {}
                        }
                    }
                }
            }
            // if the input multiplier is 0, then we can have an infinite process.
            if input_mult <= 0.0 {
                return false;
            }
        }
        // if there are required inputs that are fixed, we don't need to work about
        // infinite runs.
        true
    }

    /// # Check Buckets
    ///
    /// Whether every bucket slot of this process has an [`InputType`] that
    /// `config` allows a bucket on, see
    /// [`crate::game::config::ProcessConfig::allows_bucket`].
    ///
    /// A one-good slot always passes. Returns the first slot that breaks the
    /// rule as [`ProcessLoadError::Invalid`].
    pub fn check_buckets(&self, config: &crate::game::config::ProcessConfig) -> Result<(), ProcessLoadError> {
        for input in &self.inputs {
            if input.is_bucket() && !config.allows_bucket(&input.input_type) {
                return Err(ProcessLoadError::Invalid(format!(
                    "process {} has a bucket on a {:?} input at good {}, which the process config forbids",
                    self.id, input.input_type, input.good
                )));
            }
        }
        Ok(())
    }

    /// # Do Process
    ///
    /// Given Inputs, an optional target, and the factuals of the world, attempt to do
    /// as many iterations as possible, up to the given target.
    ///
    /// Target is always scaled with fixed inputs, not variable inputs, so throughput
    /// bonuses do allow for overshooting the target.
    ///
    /// ## Additional Notes and rules
    ///
    /// Fixed inputs and optional inputs never gain bonuses with throughput or input
    /// bonuses to keep wierd scaling interactions from occurring.
    ///
    /// Factors and capital are never consumed or destroyed, just used. They are not
    /// added to changed or used.
    ///
    /// Due to the way the logic works out, doing a process that can reach over 100%
    /// input reduction is lossy. It's not smart enough to conserve bonuses and ensure
    /// maximum benefit. So, when you make a process be aware that a greater than 100%
    /// input bonus will end up being lost. Either cap input efficiency at 100%, or
    /// break up that process into variants to keep it under the cap.
    ///
    /// ## Functional Logic
    ///
    /// 1. Check and record Factors, as they don't scale or get consumed anyway and a
    /// missing required factor stops the whole process.
    /// 2. Work on optional inputs next, getting any bonuses and effects they have.
    /// 3. With all bonuses calculated, check how many iterations can be done with
    /// required inputs. Shifting goods from optional inputs to required as needed.
    /// 4. Only do this for as many as we can guarantee the current coverage.
    /// 5. Collect results adn return to step 2 until we can't make any more iterations.
    ///
    /// ## On End and Failure
    ///
    /// Regardless of success or failure, the ProcessResult includes the last required
    /// good(s) that ran out, giving a hint to show what would be needed to do more
    /// iterations. Useful for both totally new processes, and processes that didn't
    /// reach their target.
    pub fn do_process(
        &self,
        inputs: &HashMap<usize, f64>,
        target: Option<f64>,
        factuals: &Factuals,
    ) -> ProcessResult {
        debug_assert!(
            target.is_none() || target.unwrap() > 0.0,
            "Target must be greater than 0 if provided."
        );

        // first, check factors and get bonuses.
        let bonuses = match self.check_factors(inputs) {
            Some(bonuses) => bonuses,
            None => {
                // if missing a required factor, return an empty result.
                let mut result = ProcessResult::empty();
                for factor in self.factors() {
                    if factor.slot_units(inputs) <= 0.0 {
                        result.missing_goods.push(factor.good);
                    }
                }
                return result;
            }
        };

        // loop through legs of the process until we get 0 iterations in return.
        let mut working_inputs = inputs.clone();
        let mut working_target = target.unwrap_or(f64::INFINITY);
        let mut result_acc = ProcessResult::empty();
        loop {
            let result = self.do_process_leg(
                &working_inputs,
                Some(working_target),
                (bonuses.0, bonuses.1, bonuses.2),
                factuals,
            );
            if result.iterations <= 0.0 {
                // we ran out of inputs, so find which inputs
                for req in self.requirements() {
                    if req.slot_units(&working_inputs) <= 0.0 {
                        result_acc.missing_goods.push(req.good);
                    }
                }
                break;
            }
            working_target -= result.iterations;
            result_acc.iterations += result.iterations;
            // Net changes accumulate. The next leg loses what this leg spent,
            // including when that good was also produced.
            for (good, change) in &result.changes {
                *result_acc.changes.entry(*good).or_insert(0.0) += *change;
            }
            for (&good, &spent) in &result.spent {
                *result_acc.spent.entry(good).or_insert(0.0) += spent;
                let pile = working_inputs.entry(good).or_insert(0.0);
                *pile = (*pile - spent).max(0.0);
            }
            for (good, used) in &result.used_inputs {
                *result_acc.used_inputs.entry(*good).or_insert(0.0) += *used;
                *working_inputs.entry(*good).or_insert(0.0) -= *used;
            }
            // add effects, consolidating into singular effects.
            let mut effects = vec![];
            for effect in &result.effects {
                let mut added = false;
                for existing in &mut result_acc.effects {
                    if let Some(new_effect) = existing.add(effect) {
                        *existing = new_effect;
                        added = true;
                        break;
                    }
                }
                if !added {
                    effects.push(effect.clone());
                }
            }
            result_acc.effects.extend(effects);
            // After adding up everything, break out if we reached the target.
            if working_target <= 0.0 {
                break;
            }
        }

        result_acc
    }

    /// # Check Factors
    ///
    /// Takes the inputs and returns the bonuses the facotrs give.
    ///
    /// A bucket factor's effects are scaled by the efficiency of its lead
    /// member, see [`ProcessInput::lead_member`].
    ///
    /// Result is Some(Input, Throughput, Output).
    ///
    /// If None is returned, then it is missing a required factor.
    pub(crate) fn check_factors(
        &self,
        inputs: &HashMap<usize, f64>,
    ) -> Option<(f64, f64, f64, Vec<ProcessEffect>)> {
        let mut input_mult: f64 = 1.0;
        let mut output_mult: f64 = 1.0;
        let mut throughput_mult: f64 = 1.0;
        let other_effects = vec![];

        for factor in self.factors() {
            // A bucket factor is present when any member is.
            if factor.members().iter().any(|good| inputs.contains_key(good)) {
                // if contained, check if it's optional, add optinoal effect if it's there.
                if let Some(effects) = factor.optional_effects() {
                    let scale = factor.lead_member(inputs).map_or(1.0, |good| factor.member_efficiency(good));
                    for effect in effects.iter().map(|effect| effect.scaled(scale)) {
                        match effect {
                            InputEffect::Throughput(v) => throughput_mult += v,
                            InputEffect::Input(v) => input_mult -= v,
                            InputEffect::Output(v) => output_mult += v,
                            InputEffect::ExtraOutput(_, _)
                            | InputEffect::BirthRate(_)
                            | InputEffect::MortalityRate(_, _) => assert!(
                                false,
                                "Factors cannot include extra output or birth/mortality effects."
                            ),
                        }
                    }
                }
            } else if !factor.is_optional() {
                // If not contained, and it's not optional, return none.
                return None;
            }
        }
        input_mult = input_mult.max(0.0).min(1.0);

        Some((input_mult, throughput_mult, output_mult, other_effects))
    }

    /// # Do Process Leg
    ///
    /// A helper which does a single leg of a process. In simplified terms, it takes
    /// the inputs (minus prior legs), a target it will stop at, and the bonuses
    /// gained from factuals (we don't recalculate them for each step)
    ///
    /// Each bucket slot draws its units in draw order. A member's
    /// [`ProcessInput::member_efficiency`] scales only the slot's own
    /// effects, see [`InputEffect::scaled`]: a 0.2 throughput bonus served
    /// at efficiency 1.5 is 0.3. A slot with no effects ignores efficiency.
    /// An optional bucket slot with effects draws only from its lead member,
    /// see [`ProcessInput::lead_member`], and caps the leg at that member's
    /// units, so its throughput and input bonuses are known before the
    /// iteration count is set. [`Self::do_process`] runs the next member in
    /// the next leg.
    ///
    /// This is public for testing purposes, but should not actually be called.
    pub fn do_process_leg(
        &self,
        inputs: &HashMap<usize, f64>,
        target: Option<f64>,
        bonuses: (f64, f64, f64),
        factuals: &Factuals,
    ) -> ProcessResult {
        debug_assert!(
            target.is_none() || target.unwrap() > 0.0,
            "Target must be greater than 0 if provided."
        );
        // copy over our bonuses for modding.
        let (mut input_bonus, mut throughput_bonus, mut output_bonus) = bonuses;
        // Go through optionals, finding the shortest possible and collecting bonuses along
        // the way.
        let mut optional_iters = HashMap::default();
        let mut shortest = target.unwrap_or(f64::INFINITY);
        // The one member each optional bucket slot with effects draws this
        // leg, by the slot's place in the recipe.
        let mut leads: HashMap<usize, usize> = HashMap::default();
        for (at, optional) in self.inputs.iter().enumerate() {
            if !optional.is_optional() || matches!(optional.input_type, InputType::Factor) {
                continue;
            }
            // An optional bucket with effects runs one member a leg, at
            // that member's efficiency.
            let lead = if optional.is_bucket() && optional.has_effects() { optional.lead_member(inputs) } else { None };
            let (available, scale) = match lead {
                Some(good) => (inputs.get(&good).copied().unwrap_or(0.0), optional.member_efficiency(good)),
                None => (optional.slot_units(inputs), 1.0),
            };
            if available > 0.0 {
                // Skip if none available, otherwise, add and check.
                if let Some(good) = lead {
                    leads.insert(at, good);
                }
                let iters = available / optional.amount;
                optional_iters.insert(optional.good, iters);
                shortest = shortest.min(iters);
                for effect in optional.optional_effects().into_iter().flatten() {
                    match effect.scaled(scale) {
                        // Add bonuses for our future calculation needs.
                        InputEffect::Throughput(v) => throughput_bonus += v,
                        InputEffect::Input(v) => input_bonus -= v,
                        InputEffect::Output(v) => output_bonus += v,
                        // Applied as the slot's units are drawn, below.
                        InputEffect::ExtraOutput(..) | InputEffect::BirthRate(_) | InputEffect::MortalityRate(_, _) => {}
                    }
                }
            } // if not available, skip, optional goods don't matter.
        }

        // cap input to ensure no negative input goods.
        input_bonus = input_bonus.max(0.0).min(1.0);
        // println!("Input Bonus {}, Throughput Bonus {}, Output Bonus {}", input_bonus, throughput_bonus, output_bonus);

        // next, using our guaranteed input reduction, find how many iterations we can do
        // with required goods.
        let final_input_mod = input_bonus * throughput_bonus;

        for required in self.requirements() {
            let available = required.slot_units(inputs);
            // println!("Required good {}: available {}, required per iter {}, final mod {}", required.good, available, required.amount, final_input_mod);
            let effective_cost = if required.fixed {
                required.amount
            } else {
                required.amount * final_input_mod
            };
            if effective_cost > 0.0 {
                let iters = available / effective_cost;
                shortest = shortest.min(iters);
            }
            // println!("Effective cost {}, iters {}", effective_cost, shortest);
            // emergency shortcut if we hit a shortest of 0.
            if shortest <= 0.0 {
                return ProcessResult::empty();
            }
        }

        // With final target gotten after bonuses, complete up to that shortest step.
        let mut result = ProcessResult {
            iterations: shortest,
            changes: HashMap::default(),
            spent: HashMap::default(),
            used_inputs: HashMap::default(),
            effects: Vec::new(),
            missing_goods: Vec::new(),
        };

        // record all input effects.
        for (at, input) in self.inputs.iter().enumerate() {
            // get how much we are moving.
            let change = if input.is_optional() || input.fixed {
                input.amount * shortest
            } else {
                input.amount * final_input_mod * shortest
            }
            .min(input.slot_units(inputs));
            // println!("Processing input good {}, change {}, type {:?}", input.good, change, input.input_type);
            if change <= 0.0 {
                continue;
            }
            // A bucket slot takes its members in draw order, see
            // [`ProcessInput::draw_order`]. A one-good slot takes its good.
            // An optional bucket with effects takes only its lead member.
            let order: Vec<usize> = match leads.get(&at) {
                Some(&lead) => vec![lead],
                None => input.draw_order().collect(),
            };
            let mut left = change;
            // Units drawn, and those units times their member's efficiency.
            let (mut drawn, mut weighted) = (0.0, 0.0);
            for good in order {
                if left <= 0.0 {
                    break;
                }
                let take = left.min(*inputs.get(&good).unwrap_or(&0.0));
                if take <= 0.0 {
                    continue;
                }
                left -= take;
                drawn += take;
                weighted += take * input.member_efficiency(good);
                // then record the change to where it belongs
                match input.input_type {
                    InputType::Factor => {} // skip factors
                    // capital goes to used.
                    InputType::Capital => {
                        result.used_inputs.insert(good, take);
                    }
                    // Destroyed is subtracted from changes. Spent is the gross take,
                    // so a later leg does not feed the same units when this good
                    // is also produced.
                    InputType::Destroyed => {
                        result.changes.insert(good, -take);
                        result.spent.insert(good, take);
                    }
                    // Consumed is subtracted and it's decay added to changes
                    InputType::Consumed => {
                        result.changes.insert(good, -take);
                        result.spent.insert(good, take);
                        // also add decay results to output changes.
                        // we can unwrap here since decay results are guaranteed to exist for consumed goods.
                        if let Some(spec) = factuals.goods.get(&good) {
                            for (&decay_good, &decay_rate) in &spec.decay_result {
                                let decay_amount = take * decay_rate;
                                *result.changes.entry(decay_good).or_insert(0.0) += decay_amount;
                            }
                        } else {
                            assert!(false, "Good '{}' not found!", good)
                        }
                    }
                }
            }
            // The slot's effects scale by the mean efficiency of the units
            // it drew.
            let scale = if input.is_bucket() && drawn > 0.0 { weighted / drawn } else { 1.0 };
            // lastly, add any extra effects from the input to the process result.
            if let Some(effects) = input.optional_effects() {
                for effect in effects.iter().map(|effect| effect.scaled(scale)) {
                    match &effect {
                        InputEffect::ExtraOutput(good_id, amt) => {
                            *result.changes.entry(*good_id).or_insert(0.0) += amt * shortest;
                        }
                        InputEffect::BirthRate(v) => {
                            result.effects.push(ProcessEffect::BirthRate(v * shortest));
                        }
                        InputEffect::MortalityRate(target, v) => {
                            result
                                .effects
                                .push(ProcessEffect::MortalityRate(*target, *v * shortest));
                        }
                        _ => {}
                    }
                }
            }
        }

        // now do outputs
        let final_output_mod = output_bonus * throughput_bonus;
        for output in &self.outputs {
            let change = if output.fixed {
                output.amount * shortest
            } else {
                output.amount * final_output_mod * shortest
            };
            *result.changes.entry(output.good).or_insert(0.0) += change;
        }

        // finish with process level bonuses.
        for effect in &self.effects {
            let scaled_effect = match *effect {
                ProcessEffect::Development(v) => ProcessEffect::Development(v * shortest),
                ProcessEffect::Unity(v) => ProcessEffect::Unity(v * shortest),
                ProcessEffect::Faith(v) => ProcessEffect::Faith(v * shortest),
                ProcessEffect::Authority(v) => ProcessEffect::Authority(v * shortest),
                ProcessEffect::Legitimacy(v) => ProcessEffect::Legitimacy(v * shortest),
                ProcessEffect::BirthRate(v) => ProcessEffect::BirthRate(v * shortest),
                ProcessEffect::MortalityRate(target, v) => {
                    ProcessEffect::MortalityRate(target, v * shortest)
                }
            };
            result.effects.push(scaled_effect);
        }

        result
    }
}

/// # Split Units
///
/// The units of a bucket slot's gap one buyer seeks of each member other
/// than the current good.
///
/// `split` is the slot's [`ProcessInput::split`], `gap` the units the
/// buyer still needs, and `step` the buy step. Each member's share of
/// the gap is cut to whole steps, and the part of a step left over is
/// sought as one more step when this buyer's draw for that member, from
/// `buyer`, the member and `salt`, falls under it. So over many
/// buyers a member is asked for about its share, in whole units a few
/// households at a time, and a small buyer either seeks a whole unit of it
/// or none. The members never take more than `gap` together. Returns
/// each member and its units, members with none left out. The current
/// good takes the rest.
pub fn split_units(split: &[(usize, f64)], gap: f64, step: f64, buyer: u64, salt: u64) -> Vec<(usize, f64)> {
    if !(gap > 0.0) || split.is_empty() {
        return Vec::new();
    }
    let step = if step > 0.0 { step } else { 1.0 };
    let mut left = gap;
    let mut parts = Vec::new();
    for &(good, share) in split {
        let exact = share.clamp(0.0, 1.0) * gap / step;
        let mut steps = exact.floor();
        if draw(buyer, good as u64, salt) < exact - steps {
            steps += 1.0;
        }
        let units = (steps * step).min(left);
        if units > 0.0 {
            parts.push((good, units));
            left -= units;
        }
    }
    parts
}

/// # Draw
///
/// A number from 0 up to 1 fixed by `buyer`, `good` and `salt`,
/// from a SplitMix64 mix, so the same day gives the same buyers the same
/// draw on every run. Returns that number.
fn draw(buyer: u64, good: u64, salt: u64) -> f64 {
    let mut z = buyer
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ good.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ salt.wrapping_mul(0x1656_67B1_9E37_79F9);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// # Fold Bucket Claims
///
/// Counts units claimed of a bucket slot's other members toward its current
/// good.
///
/// `claimed` holds units already covered for each good, such as stock
/// reserved for a line. A buyer seeks only a slot's current good,
/// [`ProcessInput::good`], so units reserved of another member must cover
/// it too, or the buyer would seek a second set. For each distinct bucket
/// among the inputs of `processes`, the claims of its members other than
/// the current good are added onto the current good's claim. A bucket
/// several processes share is folded once, so nothing is counted twice.
pub fn fold_bucket_claims<'a>(
    processes: impl IntoIterator<Item = &'a Process>, claimed: &mut HashMap<usize, f64>,
) {
    let mut done: HashSet<Vec<usize>> = HashSet::default();
    for process in processes {
        for input in &process.inputs {
            if !input.is_bucket() || !done.insert(input.bucket.clone()) {
                continue;
            }
            let others: f64 = input
                .bucket
                .iter()
                .filter(|&&good| good != input.good)
                .map(|good| claimed.get(good).copied().unwrap_or(0.0).max(0.0))
                .sum();
            if others > 0.0 {
                *claimed.entry(input.good).or_insert(0.0) += others;
            }
        }
    }
}

/// Share of a held stack that a run's removal may pass it by, from float
/// rounding, before [`fit_removal`] stops trimming it.
pub const FIT_TOLERANCE: f64 = 1e-9;

/// # Fit Removal
///
/// Trims a run's removal of one good to the stack it came from.
///
/// `spent` and `used` are the gross units a [`ProcessResult`] takes and
/// `held` is the stack's quantity. A run computes its take from the stack,
/// so float rounding can leave the take a few ulps above it. When the
/// total passes `held` by no more than [`FIT_TOLERANCE`] of `held` (or of
/// 1, whichever is larger), the take is cut to `held`. A take that is all
/// spent or all used becomes exactly `held`. A take of both scales `used`
/// down by the overshoot and leaves `spent` the rest of `held`. A larger
/// excess is a real overdraw and is left for the caller to catch. Returns
/// the spent and used units.
pub(crate) fn fit_removal(spent: f64, used: f64, held: f64) -> (f64, f64) {
    let removed = spent + used;
    let excess = removed - held;
    if excess <= 0.0 || held < 0.0 || excess > FIT_TOLERANCE * held.max(1.0) {
        return (spent, used);
    }
    if used == 0.0 {
        return (held, 0.0);
    }
    if spent == 0.0 {
        return (0.0, held);
    }
    let mut used = (used * held / removed).min(held);
    let mut spent = (held - used).max(0.0);
    // IEEE-754 rounding can make (held - used) + used exceed held by 1 ulp,
    // or make (held - spent) - used go slightly negative. Trim by ulps so
    // the returned pair always fits inside held in both sum and subtraction.
    while spent + used > held || (held - spent) - used < 0.0 {
        if spent > 0.0 {
            spent = f64::from_bits(spent.to_bits() - 1);
        } else if used > 0.0 {
            used = f64::from_bits(used.to_bits() - 1);
        } else {
            break;
        }
    }
    (spent, used)
}

/// # Process Result
///
/// A helper to return the results of doing a process.
///
/// Includes:
/// - Iterations completed
/// - Changes to goods from the process, including outputs and decay results of
/// destroyed inputs.
/// - Used inputs, including factors and capital, which are not consumed but are still
/// important to record.
/// - Effects produced by the process, such as research or culture.
#[derive(Debug, Clone)]
pub struct ProcessResult {
    /// The number of iterations completed in total.
    pub iterations: f64,
    /// The changes to the goods input, negative means destroyed, positive means created.
    pub changes: HashMap<usize, f64>,
    /// Gross units of each destroyed or consumed input this result took.
    ///
    /// Kept apart from [`Self::changes`] so a good that is also produced
    /// still leaves the working pile. The next leg does not feed those
    /// units again. The net on [`Self::changes`] is unchanged.
    pub spent: HashMap<usize, f64>,
    /// Inputs that were used, but not consumed, always peositive value.
    pub used_inputs: HashMap<usize, f64>,
    /// Any addititional effects produced by the process.
    pub effects: Vec<ProcessEffect>,
    /// The goods that caused us to stop.
    ///
    /// Should only be empty if the process ends by running out of goods, not because
    /// of reaching it's target.
    pub missing_goods: Vec<usize>,
}

impl ProcessResult {
    /// # Empty
    ///
    /// An empty process result, with 0 iterations, no changes, no used inputs, and no effects.
    pub fn empty() -> Self {
        Self {
            iterations: 0.0,
            changes: HashMap::default(),
            spent: HashMap::default(),
            used_inputs: HashMap::default(),
            effects: Vec::new(),
            missing_goods: Vec::new(),
        }
    }
}

/// # Process Input
///
/// The data for an input slot of a process.
///
/// A slot takes one good, or a bucket of goods that are all valid for it,
/// the way a desire takes several goods. A bucket slot runs on any mix of
/// its members held, one unit of a member standing for one unit of the
/// slot. Whether a slot of a given [`InputType`] may be a bucket is the
/// [`crate::game::config::ProcessConfig`] invariant, checked by
/// [`Process::check_buckets`].
#[derive(Debug, Clone)]
pub struct ProcessInput {
    /// The Good for input.
    ///
    /// For a bucket slot this is its current good: the member buyers seek
    /// and costing prices the slot at. It starts as the first member, and
    /// [`crate::game::factuals::Factuals::pick_bucket_goods`] moves it to
    /// the member with the lowest cost per unit, see [`Self::pick_member`].
    pub good: usize,
    /// Every good this slot takes, in data order, [`Self::good`] among them.
    /// Empty for a slot that takes only [`Self::good`].
    pub bucket: Vec<usize>,
    /// The day's shares of this slot's demand that go to members other
    /// than [`Self::good`], cheapest first, each member and its share of
    /// the slot's units. [`Self::good`] takes the rest. Empty sends it all
    /// to [`Self::good`].
    /// [`crate::game::factuals::Factuals::pick_bucket_goods`] sets it, and
    /// buyers turn it into whole units with [`split_units`].
    pub split: Vec<(usize, f64)>,
    /// Efficiency of each [`Self::bucket`] member, in bucket order. It
    /// scales the slot's own effects for the runs a member serves, so a 0.2
    /// throughput bonus at efficiency 1.5 is 0.3, see
    /// [`Process::do_process_leg`]. A slot with no effects ignores it.
    /// Empty is 1 for every member, see [`Self::member_efficiency`].
    pub efficiency: Vec<f64>,
    /// The Amount needed per iteration.
    pub amount: f64,
    /// Whether the input is effected by Throughput or input bonuses.
    pub fixed: bool,
    /// Defines how the input and output of the good works.
    pub input_type: InputType,
    /// Defines the input as optional if this is Some().
    /// Additional Effects can be added to to the vector contained.
    ///
    /// Optional goods are never effected by input or throughput bonuses.
    optional_and_effects: Option<Vec<InputEffect>>,
}

impl ProcessInput {
    /// # New
    ///
    /// Create a new process input with the given good, amount, fixed status, input type, and optional status.
    pub fn new(
        good: usize,
        amount: f64,
        fixed: bool,
        input_type: InputType,
        optional: bool,
    ) -> Self {
        debug_assert!(
            amount.is_finite() && amount > 0.0,
            "Input amount must be finite and greater than 0."
        );
        ProcessInput {
            good,
            amount,
            fixed,
            input_type,
            bucket: Vec::new(),
            split: Vec::new(),
            efficiency: Vec::new(),
            optional_and_effects: if optional { Some(Vec::new()) } else { None },
        }
    }

    /// # With Bucket
    ///
    /// Makes this slot a bucket of the goods in `members`, in that order.
    ///
    /// The first member becomes [`Self::good`]. A list of one good leaves a
    /// plain one-good slot. Returns the slot.
    ///
    /// ## Asserts
    ///
    /// `members` is not empty and repeats no good.
    pub fn with_bucket(mut self, members: Vec<usize>) -> Self {
        debug_assert!(!members.is_empty(), "a bucket needs a member");
        debug_assert!(
            members.iter().collect::<HashSet<_>>().len() == members.len(),
            "a bucket repeats a good"
        );
        self.good = members[0];
        self.bucket = if members.len() > 1 { members } else { Vec::new() };
        self
    }

    /// # With Efficiency
    ///
    /// Sets the efficiency of each bucket member, in bucket order,
    /// see [`Self::efficiency`]. Returns the slot.
    ///
    /// ## Asserts
    ///
    /// The slot is a bucket, `efficiency` has one entry per member, and
    /// each is finite and above 0.
    pub fn with_efficiency(mut self, efficiency: Vec<f64>) -> Self {
        debug_assert!(self.is_bucket() && efficiency.len() == self.bucket.len(), "one efficiency per bucket member");
        debug_assert!(efficiency.iter().all(|value| value.is_finite() && *value > 0.0));
        self.efficiency = efficiency;
        self
    }

    /// # Member Efficiency
    ///
    /// The efficiency of member `good`, see [`Self::efficiency`]: 1
    /// when the slot lists none or `good` is not a member. Returns it.
    pub fn member_efficiency(&self, good: usize) -> f64 {
        self.bucket
            .iter()
            .position(|&member| member == good)
            .and_then(|at| self.efficiency.get(at).copied())
            .unwrap_or(1.0)
    }

    /// # Effect Scale
    ///
    /// How much member `good` multiplies this slot's benefit: its
    /// [`Self::member_efficiency`] when the slot has effects, see
    /// [`Self::has_effects`], and 1 when it has none, since efficiency
    /// only scales effects. Returns it.
    pub fn effect_scale(&self, good: usize) -> f64 {
        if self.has_effects() { self.member_efficiency(good) } else { 1.0 }
    }

    /// # Lead Member
    ///
    /// The member a run takes from `held` first: the first member in
    /// [`Self::draw_order`] with units above 0, or else the first one
    /// `held` lists at all. None when `held` lists no member. Returns it.
    pub fn lead_member(&self, held: &HashMap<usize, f64>) -> Option<usize> {
        self.draw_order()
            .find(|good| held.get(good).is_some_and(|&units| units > 0.0))
            .or_else(|| self.draw_order().find(|good| held.contains_key(good)))
    }

    /// # Lead By
    ///
    /// The member a run takes first when `held` gives each member's units:
    /// the first member in [`Self::draw_order`] with units above 0, as
    /// [`Self::lead_member`] picks it. With none held, [`Self::good`], the
    /// first in draw order. Returns that member.
    pub fn lead_by(&self, held: impl Fn(usize) -> f64) -> usize {
        self.draw_order().find(|&good| held(good) > 0.0).unwrap_or(self.good)
    }

    /// # Is Bucket
    ///
    /// Whether this slot takes more than one good. Returns that check.
    pub fn is_bucket(&self) -> bool {
        !self.bucket.is_empty()
    }

    /// # Members
    ///
    /// Every good this slot takes: the bucket in data order, or just
    /// [`Self::good`] for a one-good slot. Returns that list.
    pub fn members(&self) -> &[usize] {
        if self.bucket.is_empty() { std::slice::from_ref(&self.good) } else { &self.bucket }
    }

    /// # Holds Good
    ///
    /// Whether `good` is one of [`Self::members`]. Returns that check.
    pub fn holds_good(&self, good: usize) -> bool {
        self.members().contains(&good)
    }

    /// # Draw Order
    ///
    /// The order a run takes this slot's members from stock: [`Self::good`]
    /// first, then the other members in data order. Returns the goods, as
    /// an iterator that does not allocate.
    pub fn draw_order(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.good).chain(self.bucket.iter().copied().filter(move |&good| good != self.good))
    }

    /// # Slot Units
    ///
    /// Units of this slot `held` covers: the sum of every member's
    /// units in it. A missing member is 0. Returns that sum.
    pub fn slot_units(&self, held: &HashMap<usize, f64>) -> f64 {
        self.units_by(|good| held.get(&good).copied().unwrap_or(0.0))
    }

    /// # Units By
    ///
    /// [`Self::slot_units`] with each member's units read by `held`.
    /// Negative reads count as 0. Returns that sum.
    pub fn units_by(&self, held: impl Fn(usize) -> f64) -> f64 {
        self.members().iter().map(|&good| held(good).max(0.0)).sum()
    }

    /// # Unit Cost
    ///
    /// What one unit of a member costs this slot per run.
    ///
    /// `price` is the member's market value. A capital slot keeps the
    /// unit, so a run costs only the share it wears away,
    /// [`crate::game::deal::wear_rate`] of `working_decay` and
    /// `min_wear`: a longer lasting member costs less a run. Any other
    /// slot costs the full price. Returns that cost.
    pub fn unit_cost(&self, price: f64, working_decay: f64, min_wear: f64) -> f64 {
        match self.input_type {
            InputType::Capital => price * crate::game::deal::wear_rate(working_decay, min_wear),
            _ => price,
        }
    }

    /// # Pick Member
    ///
    /// The member this slot should seek.
    ///
    /// `cost` gives a member's cost per unit, see [`Self::unit_cost`],
    /// or None when the member cannot be had, such as a good no one offers,
    /// makes, or has traded. The cheapest member wins, the earlier member on
    /// a tie. [`Self::good`] stays unless the winner costs less than
    /// `(1 - margin)` of it, so the pick does not flip on small price
    /// moves, or unless [`Self::good`] cannot be had. With no member to be
    /// had, [`Self::good`] stays. A one-good slot returns its good. Returns
    /// the member.
    pub fn pick_member(&self, cost: impl Fn(usize) -> Option<f64>, margin: f64) -> usize {
        if !self.is_bucket() {
            return self.good;
        }
        let mut best: Option<(usize, f64)> = None;
        for &good in &self.bucket {
            let Some(unit) = cost(good) else {
                continue;
            };
            debug_assert!(unit.is_finite() && unit >= 0.0);
            if best.is_none_or(|(_, low)| unit < low) {
                best = Some((good, unit));
            }
        }
        let Some((winner, low)) = best else {
            return self.good;
        };
        match cost(self.good) {
            Some(current) if low >= current * (1.0 - margin.clamp(0.0, 1.0)) => self.good,
            _ => winner,
        }
    }

    /// # With Optional
    ///
    /// Make this input optional and add the given effect to the vector of effects produced by this input.
    pub fn with_optional(mut self, effect: InputEffect) -> Self {
        if let Some(effects) = &mut self.optional_and_effects {
            effects.push(effect);
        } else {
            self.optional_and_effects = Some(vec![effect]);
        }
        self
    }

    /// # Is Optional
    ///
    /// Returns true if this input is optional, false otherwise.
    pub fn is_optional(&self) -> bool {
        self.optional_and_effects.is_some()
    }

    /// # Optional Effects
    ///
    /// Returns the vector of effects produced by this input if it is optional, None otherwise.
    pub fn optional_effects(&self) -> Option<&Vec<InputEffect>> {
        self.optional_and_effects.as_ref()
    }

    /// # Has Effects
    ///
    /// Whether this slot lists at least one [`InputEffect`]. Returns it.
    pub fn has_effects(&self) -> bool {
        self.optional_and_effects.as_ref().is_some_and(|effects| !effects.is_empty())
    }
}

/// # Input Type
///
/// Defines how the good interacts with input and it's consumption.
#[derive(Debug, Clone)]
pub enum InputType {
    /// Good Is destroyed, it's decay result does not get added to output.
    Destroyed,
    /// Good is destroyed, but it's decay result is also added to output.
    Consumed,
    /// Good is not destroyed, instead it is just used.
    /// Never produces it's result output from this.
    Capital,
    /// Good is not destroyed and it's amount does not matter. Any amount of this good
    /// covers all processes that could possibly be done.
    ///
    /// Used for environmental factors typically.
    Factor,
}

/// # Input Effect
///
/// Additional Effects produced by a specific input when included in a process.
#[derive(Debug, Clone)]
pub enum InputEffect {
    /// An additive percent increase in both input and output goods produced by the process.
    ///
    /// Does not effect Fixed Goods.
    Throughput(f64),
    /// An additive precent reduction to the number of input goods needed.
    ///
    /// Does not effect fixed goods.
    Input(f64),
    /// An additive percent bonuse to all goods of the process.
    Output(f64),
    /// An additional output added to the process on top of all others, when this is
    /// included in the process.
    ExtraOutput(usize, f64),
    /// Additional birth-per-woman rate for workers attached to this process.
    BirthRate(f64),
    /// Additional mortality rate for workers, targeted by household subgroup.
    MortalityRate(HouseholdTarget, f64),
}

impl InputEffect {
    /// # Scaled
    ///
    /// This effect with its value times `by`, a bucket member's
    /// efficiency, see [`ProcessInput::efficiency`]. A 0.2 throughput
    /// bonus scaled by 1.5 is 0.3, and an extra output's amount is scaled
    /// the same way. 1 leaves it as it is. Returns the scaled effect.
    pub fn scaled(&self, by: f64) -> InputEffect {
        match *self {
            InputEffect::Throughput(v) => InputEffect::Throughput(v * by),
            InputEffect::Input(v) => InputEffect::Input(v * by),
            InputEffect::Output(v) => InputEffect::Output(v * by),
            InputEffect::ExtraOutput(good, amount) => InputEffect::ExtraOutput(good, amount * by),
            InputEffect::BirthRate(v) => InputEffect::BirthRate(v * by),
            InputEffect::MortalityRate(target, v) => InputEffect::MortalityRate(target, v * by),
        }
    }
}

/// # Process Output
///
/// The details of a process's outputs.
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    /// The good produced by the process.
    pub good: usize,
    /// The Amount of the good produced per iteration of the process completed.
    pub amount: f64,
    /// Whether the output scales with output and throughput bonuses.
    pub fixed: bool,
}

impl ProcessOutput {
    /// # New
    ///
    /// One output row.
    ///
    /// `good` is the good id. `amount` is units per iteration and must be
    /// finite and greater than 0. `fixed` marks an output that does not
    /// scale with bonuses.
    pub fn new(good: usize, amount: f64, fixed: bool) -> Self {
        debug_assert!(
            amount.is_finite() && amount > 0.0,
            "Output amount must be finite and greater than 0."
        );
        ProcessOutput {
            good,
            amount,
            fixed,
        }
    }
}

/// # Process Tag
/// 
/// The tags available for a process. Not excluvise with each other, but
/// not all should be mixed.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessTag {
    /// Internal processes are 'helper' processes, which everyone has access to and can 
    /// be used for transformations that have some complexity to them, like Transportation use.
    Internal,
    /// Process is instant, allowing it to be inserted and used in random places.
    Instant,
    /// Agricultural processes are used for farming and related activities.
    /// Typically requires land, seed (seed grain) or capital (orchards), and correct climate
    /// alongside other inputs.
    Agricultural,
    /// Extraction processes are used for gathering raw materials from the environment.
    Extraction,
    /// Craft processes are simple production processes that anyone could do as a cottage industry.
    Craft,
    /// Industrial processes are complex production methods that typically require heavy machinery, 
    /// skilled labor, and significant capital investment, or advanced technology.
    Industrial,
    /// Maintenance processes are used for repairing and upkeep of equipment and infrastructure.
    /// 
    /// These are allowed to consume used goods and refresh them to keep them intact.
    Maintenance,
    /// Labor processes are used for transforming time and skills into labors for more complex
    /// processes.
    Labor,
    /// Subsistence processes are options a pop runs with the time its job
    /// lines leave, see [`crate::game::pop::Pop::run_subsistence`]. Their
    /// time input is in household-days and their outputs are per household
    /// run. A subsistence process needs a required time input and is never
    /// labor or industrial.
    Subsistence,
    /// Institution processes are special. Only an institution that lists
    /// the process may run it. A church's services are one.
    Institution,
}

/// Failed to load processes from a world-data file.
#[derive(Debug)]
pub enum ProcessLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    Duplicate(usize),
    DuplicateInput { process: usize, good: usize },
    Invalid(String),
}

impl fmt::Display for ProcessLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read processes: {err}"),
            Self::Toml(err) => write!(f, "parse processes: {err}"),
            Self::Duplicate(id) => write!(f, "duplicate process id {id} in world data"),
            Self::DuplicateInput { process, good } => write!(f, "process {process} repeats input good {good}"),
            Self::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ProcessLoadError {}

/// TOML document that carries a `processes` array. Other tables are ignored.
#[derive(Debug, Deserialize)]
struct ProcessesFile {
    #[serde(default)]
    processes: Vec<ProcessFile>,
}

#[derive(Debug, Deserialize)]
struct ProcessFile {
    id: usize,
    name: String,
    #[serde(default)]
    tech_source: usize,
    #[serde(default)]
    inputs: Vec<ProcessInputFile>,
    #[serde(default)]
    outputs: Vec<ProcessOutputFile>,
    #[serde(default)]
    effects: Vec<ProcessEffectFile>,
    /// Management overhead. Omitted world data is 1.0.
    #[serde(default = "default_process_complexity")]
    complexity: f64,
    /// [`ProcessTag`] names. An omitted list is empty.
    #[serde(default)]
    tags: Vec<ProcessTag>,
    /// Industry tags, see [`Process::categories`]. An omitted list is empty.
    #[serde(default)]
    categories: Vec<String>,
}

/// # Default Process Complexity
///
/// World data that omits complexity loads as 1.0.
fn default_process_complexity() -> f64 {
    1.0
}

/// One input row. It names a single `good`, or a `bucket` list of goods
/// that are all valid for the slot, see [`ProcessInput::bucket`].
#[derive(Debug, Deserialize)]
struct ProcessInputFile {
    #[serde(default)]
    good: Option<usize>,
    #[serde(default)]
    bucket: Vec<usize>,
    /// Output efficiency of each bucket member, see
    /// [`ProcessInput::efficiency`]. An omitted list is 1 for every member.
    #[serde(default)]
    efficiency: Vec<f64>,
    amount: f64,
    #[serde(default)]
    fixed: bool,
    #[serde(default, rename = "type")]
    kind: InputTypeFile,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    optional_effects: Vec<InputEffectFile>,
}

#[derive(Debug, Deserialize)]
struct ProcessOutputFile {
    good: usize,
    amount: f64,
    #[serde(default)]
    fixed: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum InputTypeFile {
    #[default]
    Destroyed,
    Consumed,
    Capital,
    Factor,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum InputEffectFile {
    Throughput(f64),
    Input(f64),
    Output(f64),
    ExtraOutput { good: usize, amount: f64 },
    BirthRate(f64),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProcessEffectFile {
    Development(f64),
    Unity(f64),
    Faith(f64),
    Authority(f64),
    Legitimacy(f64),
    BirthRate(f64),
}

impl Process {
    /// # Load From Path
    ///
    /// `path` is a TOML file. `goods` are the goods already loaded, keyed by id.
    ///
    /// Reads the file and passes the text to [`Self::load_from_toml`].
    /// Returns the processes keyed by id, or the first error.
    pub fn load_from_path(
        path: impl AsRef<Path>,
        goods: &HashMap<usize, Good>,
    ) -> Result<HashMap<usize, Process>, ProcessLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(ProcessLoadError::Io)?;
        Self::load_from_toml(&text, goods)
    }

    /// # Load From Toml
    ///
    /// `text` is a TOML document. `goods` are the goods already loaded, keyed by id.
    /// The `processes` array is read. Other tables stay for their own loaders.
    ///
    /// An empty `goods` map does not check good ids, so a process document can
    /// load before any goods. A non-empty map rejects a good id that is missing.
    /// Complexity and amounts must be finite and greater than 0.
    /// `tags` are [`ProcessTag`] names. An omitted list is empty. A
    /// process tagged `subsistence` needs a required time input and may not
    /// also be tagged `labor` or `industrial`. `categories` are industry
    /// tags, see [`Process::categories`]. An omitted list is empty, and a
    /// blank or repeated tag is an error.
    ///
    /// Returns the processes keyed by id, or the first error.
    pub fn load_from_toml(
        text: &str,
        goods: &HashMap<usize, Good>,
    ) -> Result<HashMap<usize, Process>, ProcessLoadError> {
        let file: ProcessesFile = toml::from_str(text).map_err(ProcessLoadError::Toml)?;
        let mut processes = HashMap::default();
        for row in file.processes {
            if processes.contains_key(&row.id) {
                return Err(ProcessLoadError::Duplicate(row.id));
            }
            let process = row.into_process(goods)?;
            processes.insert(process.id, process);
        }
        Ok(processes)
    }
}

impl ProcessFile {
    fn into_process(self, goods: &HashMap<usize, Good>) -> Result<Process, ProcessLoadError> {
        let id = self.id;
        check_process_complexity(id, self.complexity)?;
        let mut process =
            Process::new(id, self.name, self.tech_source).with_complexity(self.complexity);
        for input in self.inputs {
            let input = input.into_input(id, goods)?;
            process = process.with_input(input);
        }
        for output in self.outputs {
            process = process.with_output(output.into_output(id, goods)?);
        }
        for effect in self.effects {
            process = process.with_effect(effect.into());
        }
        process.process_tags = self.tags;
        process.categories = check_categories(id, self.categories)?;
        check_subsistence(&process)?;
        Ok(process)
    }
}

/// # Check Categories
///
/// `categories` are the industry tags of process `process`, see
/// [`Process::categories`]. Each is trimmed. A blank tag or a repeat is an
/// invalid process. Returns the trimmed tags.
fn check_categories(process: usize, categories: Vec<String>) -> Result<Vec<String>, ProcessLoadError> {
    let mut seen = HashSet::default();
    let mut tags = Vec::with_capacity(categories.len());
    for tag in categories {
        let tag = tag.trim().to_string();
        if tag.is_empty() || !seen.insert(tag.clone()) {
            return Err(ProcessLoadError::Invalid(format!("process {process} has a blank or repeated category")));
        }
        tags.push(tag);
    }
    Ok(tags)
}

/// # Check Subsistence
///
/// `process` is a loaded process.
///
/// A process that is not [`Process::is_subsistence`] passes. A subsistence
/// process needs a required time input and may not be labor or industrial.
/// Anything else is an invalid process.
fn check_subsistence(process: &Process) -> Result<(), ProcessLoadError> {
    if !process.is_subsistence() {
        return Ok(());
    }
    if process.required_time() <= 0.0 {
        return Err(ProcessLoadError::Invalid(format!(
            "subsistence process {} needs a required time input",
            process.id
        )));
    }
    let barred = process
        .process_tags
        .iter()
        .any(|tag| matches!(tag, ProcessTag::Labor | ProcessTag::Industrial));
    if barred {
        return Err(ProcessLoadError::Invalid(format!(
            "subsistence process {} may not be labor or industrial",
            process.id
        )));
    }
    Ok(())
}

impl ProcessInputFile {
    fn into_input(
        self,
        process: usize,
        goods: &HashMap<usize, Good>,
    ) -> Result<ProcessInput, ProcessLoadError> {
        check_process_amount(process, "input", self.amount)?;
        let members = match (self.good, self.bucket.is_empty()) {
            (Some(good), true) => vec![good],
            (None, false) => self.bucket,
            _ => {
                return Err(ProcessLoadError::Invalid(format!(
                    "process {process} input needs one of good or bucket"
                )));
            }
        };
        let mut seen = HashSet::default();
        for &good in &members {
            check_process_good(process, good, goods)?;
            if !seen.insert(good) {
                return Err(ProcessLoadError::DuplicateInput { process, good });
            }
            // Time is counted on its own everywhere, so it never shares a slot.
            if good == TIME && members.len() > 1 {
                return Err(ProcessLoadError::Invalid(format!(
                    "process {process} puts time in a bucket"
                )));
            }
        }
        let optional = self.optional || !self.optional_effects.is_empty();
        let mut input = ProcessInput::new(
            members[0],
            self.amount,
            self.fixed,
            self.kind.into(),
            optional,
        )
        .with_bucket(members);
        if !self.efficiency.is_empty() {
            let fits = input.is_bucket() && self.efficiency.len() == input.bucket.len();
            if !fits || self.efficiency.iter().any(|value| !(value.is_finite() && *value > 0.0)) {
                return Err(ProcessLoadError::Invalid(format!(
                    "process {process} input efficiency needs one finite value above 0 per bucket member"
                )));
            }
            input = input.with_efficiency(self.efficiency);
        }
        for effect in self.optional_effects {
            input = input.with_optional(effect.into());
        }
        Ok(input)
    }
}

impl ProcessOutputFile {
    fn into_output(
        self,
        process: usize,
        goods: &HashMap<usize, Good>,
    ) -> Result<ProcessOutput, ProcessLoadError> {
        check_process_amount(process, "output", self.amount)?;
        check_process_good(process, self.good, goods)?;
        Ok(ProcessOutput::new(self.good, self.amount, self.fixed))
    }
}

/// # Check Process Complexity
///
/// `process` is the process id. `complexity` is the value from world data.
///
/// Accepts a finite number greater than 0. Anything else is an invalid process.
fn check_process_complexity(process: usize, complexity: f64) -> Result<(), ProcessLoadError> {
    if complexity > 0.0 && complexity.is_finite() {
        Ok(())
    } else {
        Err(ProcessLoadError::Invalid(format!(
            "process {process} complexity must be finite and > 0"
        )))
    }
}

/// # Check Process Amount
///
/// `process` is the process id. `kind` is `"input"` or `"output"`. `amount`
/// is the value from world data.
///
/// Accepts a finite number greater than 0. Anything else is an invalid process.
fn check_process_amount(
    process: usize,
    kind: &str,
    amount: f64,
) -> Result<(), ProcessLoadError> {
    if amount > 0.0 && amount.is_finite() {
        Ok(())
    } else {
        Err(ProcessLoadError::Invalid(format!(
            "process {process} {kind} amount must be finite and > 0"
        )))
    }
}

/// # Check Process Good
///
/// `process` is the process id. `good` is the good id named by that row.
/// `goods` are the goods already loaded.
///
/// An empty `goods` map skips the check. A non-empty map requires `good`.
fn check_process_good(
    process: usize,
    good: usize,
    goods: &HashMap<usize, Good>,
) -> Result<(), ProcessLoadError> {
    if goods.is_empty() || goods.contains_key(&good) {
        Ok(())
    } else {
        Err(ProcessLoadError::Invalid(format!(
            "process {process} references missing good {good}"
        )))
    }
}

impl From<InputTypeFile> for InputType {
    fn from(kind: InputTypeFile) -> Self {
        match kind {
            InputTypeFile::Destroyed => InputType::Destroyed,
            InputTypeFile::Consumed => InputType::Consumed,
            InputTypeFile::Capital => InputType::Capital,
            InputTypeFile::Factor => InputType::Factor,
        }
    }
}

impl From<InputEffectFile> for InputEffect {
    fn from(effect: InputEffectFile) -> Self {
        match effect {
            InputEffectFile::Throughput(v) => InputEffect::Throughput(v),
            InputEffectFile::Input(v) => InputEffect::Input(v),
            InputEffectFile::Output(v) => InputEffect::Output(v),
            InputEffectFile::ExtraOutput { good, amount } => InputEffect::ExtraOutput(good, amount),
            InputEffectFile::BirthRate(v) => InputEffect::BirthRate(v),
        }
    }
}

impl From<ProcessEffectFile> for ProcessEffect {
    fn from(effect: ProcessEffectFile) -> Self {
        match effect {
            ProcessEffectFile::Development(v) => ProcessEffect::Development(v),
            ProcessEffectFile::Unity(v) => ProcessEffect::Unity(v),
            ProcessEffectFile::Faith(v) => ProcessEffect::Faith(v),
            ProcessEffectFile::Authority(v) => ProcessEffect::Authority(v),
            ProcessEffectFile::Legitimacy(v) => ProcessEffect::Legitimacy(v),
            ProcessEffectFile::BirthRate(v) => ProcessEffect::BirthRate(v),
        }
    }
}

#[cfg(test)]
mod processes {
    use crate::game::{
        factuals::Factuals,
        good::Good,
        process::{
            InputEffect, InputType, Process, ProcessEffect, ProcessInput, ProcessOutput, ProcessTag,
        },
    };
    use crate::game::util::HashMap;
    // --- Minimal helpers to keep tests readable ---

    static REQ_GOOD: usize = 10;
    static OUT_GOOD: usize = 20;
    static OPTIN_GOOD: usize = 30;
    static OPTIN_EFFECT: InputEffect = InputEffect::Input(0.2);
    static OPTOUT_GOOD: usize = 31;
    static OPTOUT_EFFECT: InputEffect = InputEffect::Output(0.3);
    static OPTTHROUGH_GOOD: usize = 32;
    static OPTTHROUGH_EFFECT: InputEffect = InputEffect::Throughput(0.25);
    static FIXED_GOOD: usize = 40;
    static FACTOR_GOOD: usize = 99;
    static CONSUMED_GOOD: usize = 100;
    static CAPITAL_GOOD: usize = 50;
    static DECAY_OUTPUT: usize = 200;

    fn make_factuals(goods: Vec<Good>) -> Factuals {
        let mut factuals = Factuals::new();
        for g in goods {
            factuals.goods.insert(g.id, g);
        }
        factuals
    }

    fn make_input(good: usize, amount: f64, fixed: bool, itype: InputType) -> ProcessInput {
        ProcessInput::new(good, amount, fixed, itype, false)
    }

    fn make_optional_input(
        good: usize,
        amount: f64,
        fixed: bool,
        itype: InputType,
        effects: Vec<InputEffect>,
    ) -> ProcessInput {
        let mut inp = ProcessInput::new(good, amount, fixed, itype, true);
        for e in effects {
            inp = inp.with_optional(e);
        }
        inp
    }

    fn make_process() -> Process {
        Process::new(0, "Test", 0)
            .with_input(make_input(REQ_GOOD, 1.0, false, InputType::Destroyed))
            .with_output(ProcessOutput::new(OUT_GOOD, 1.0, false))
    }

    fn make_good(id: usize, name: &str, decay_result: HashMap<usize, f64>) -> Good {
        Good {
            id,
            name: name.to_string(),
            class: None,
            tags: Default::default(),
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result,
            mass: 1.0,
            volume: 1.0,
            categories: vec![],
            storage: Default::default(),
            // add any other fields your Good actually has
        }
    }

    mod check_factor {
        use super::*;

        #[test]
        fn test_without_factors() {
            let process = make_process();

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(FACTOR_GOOD, 1.0);

            // Initial check, no factors, returns some with 1.0 in all parts.
            let result = process.check_factors(&available);
            if let Some((input, throughput, output, _)) = result {
                assert_eq!(input, 1.0, "Input Incorrect.");
                assert_eq!(throughput, 1.0, "Throughput Incorrect.");
                assert_eq!(output, 1.0, "Output Incorrect.");
            } else {
                assert!(false, "Did not return Correct value.");
            }
        }

        #[test]
        fn test_with_required_factors() {
            let process =
                make_process().with_input(make_input(FACTOR_GOOD, 1.0, false, InputType::Factor));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            // Initial check, no factors, returns None
            let result = process.check_factors(&available);
            if let Some(_) = result {
                assert!(false, "Returned Some when it shouldn't have.");
            } else {
                assert!(true, "Did not return Correct value.");
            }

            // Include factors, expect output.
            available.insert(FACTOR_GOOD, 1.0);

            let result = process.check_factors(&available);
            if let Some((input, throughput, output, _)) = result {
                assert_eq!(input, 1.0, "Input Incorrect.");
                assert_eq!(throughput, 1.0, "Throughput Incorrect.");
                assert_eq!(output, 1.0, "Output Incorrect.");
            } else {
                assert!(false, "Did not return Correct value.");
            }
        }

        #[test]
        fn test_with_optional_factors() {
            let process = make_process()
                .with_input(make_optional_input(
                    OPTIN_GOOD,
                    1.0,
                    false,
                    InputType::Factor,
                    vec![OPTIN_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTTHROUGH_GOOD,
                    1.0,
                    false,
                    InputType::Factor,
                    vec![OPTTHROUGH_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTOUT_GOOD,
                    1.0,
                    false,
                    InputType::Factor,
                    vec![OPTOUT_EFFECT.clone()],
                ));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            // Initial check, no factors, returns baseline.
            let result = process.check_factors(&available);
            if let Some((input, throughput, output, _)) = result {
                assert_eq!(input, 1.0, "Input Incorrect.");
                assert_eq!(throughput, 1.0, "Throughput Incorrect.");
                assert_eq!(output, 1.0, "Output Incorrect.");
            } else {
                assert!(false, "Did not return Correct value.");
            }

            // Include factors, expect output.
            available.insert(OPTIN_GOOD, 1.0);

            let result = process.check_factors(&available);
            if let Some((input, throughput, output, _)) = result {
                assert_eq!(input, 0.8, "Input Incorrect.");
                assert_eq!(throughput, 1.0, "Throughput Incorrect.");
                assert_eq!(output, 1.0, "Output Incorrect.");
            } else {
                assert!(false, "Did not return Correct value.");
            }

            available.insert(OPTTHROUGH_GOOD, 1.0);

            let result = process.check_factors(&available);
            if let Some((input, throughput, output, _)) = result {
                assert_eq!(input, 0.8, "Input Incorrect.");
                assert_eq!(throughput, 1.25, "Throughput Incorrect.");
                assert_eq!(output, 1.0, "Output Incorrect.");
            } else {
                assert!(false, "Did not return Correct value.");
            }

            available.insert(OPTOUT_GOOD, 1.0);

            let result = process.check_factors(&available);
            if let Some((input, throughput, output, _)) = result {
                assert_eq!(input, 0.8, "Input Incorrect.");
                assert_eq!(throughput, 1.25, "Throughput Incorrect.");
                assert_eq!(output, 1.3, "Output Incorrect.");
            } else {
                assert!(false, "Did not return Correct value.");
            }
        }
    }

    mod do_process_leg_should {
        use super::*;

        #[test]
        fn return_empty_result_correctly() {
            let process = make_process();

            let available = HashMap::default();

            let factuals = make_factuals(vec![]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 0.0);
            assert_eq!(result.changes.len(), 0);
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn return_complete_success_on_simple_process() {
            let process = make_process();

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn return_complete_success_with_capital() {
            let process =
                make_process().with_input(make_input(CAPITAL_GOOD, 1.0, true, InputType::Capital));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(CAPITAL_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 1);
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&100.0));
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn return_complete_success_with_consumed_input() {
            let process = make_process().with_input(make_input(
                CONSUMED_GOOD,
                1.0,
                false,
                InputType::Consumed,
            ));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(CONSUMED_GOOD, 100.0);

            let factuals = make_factuals(vec![make_good(
                CONSUMED_GOOD,
                "Consumed",
                vec![(DECAY_OUTPUT, 1.0)].into_iter().collect(),
            )]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&CONSUMED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn return_partial_success() {
            let process = make_process().with_input(make_input(
                CAPITAL_GOOD,
                1.0,
                false,
                InputType::Destroyed,
            ));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 50.0);
            available.insert(CAPITAL_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 3);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&CAPITAL_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn return_success_with_optional_input_but_none_given() {
            let process = make_process().with_input(make_optional_input(
                OPTIN_GOOD,
                1.0,
                false,
                InputType::Destroyed,
                vec![OPTIN_EFFECT.clone()],
            ));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn correctly_include_factor_bonuses_and_fixed_input() {
            let process = make_process()
                .with_input(make_input(FIXED_GOOD, 1.0, true, InputType::Destroyed))
                .with_output(ProcessOutput::new(FACTOR_GOOD, 1.0, true));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(FIXED_GOOD, 100.0);

            let factuals = make_factuals(vec![]);

            // Input Bonus
            let result = process.do_process_leg(&available, None, (0.5, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // Throughput Bonus
            let result = process.do_process_leg(&available, None, (1.0, 2.0, 1.0), &factuals);

            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // Output Bonus
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 2.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&200.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // Overlapping Bonii
            let result = process.do_process_leg(&available, None, (0.5, 4.0, 2.0), &factuals);

            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&400.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn correctly_use_optional_goods_and_bonuses() {
            let og_process = make_process()
                .with_input(make_input(FIXED_GOOD, 1.0, true, InputType::Destroyed))
                .with_output(ProcessOutput::new(FACTOR_GOOD, 1.0, true));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(FIXED_GOOD, 100.0);
            available.insert(OPTIN_GOOD, 100.0);
            available.insert(OPTTHROUGH_GOOD, 100.0);
            available.insert(OPTOUT_GOOD, 100.0);

            let factuals = make_factuals(vec![]);

            // Input Bonus
            let process = og_process.clone().with_input(make_optional_input(
                OPTIN_GOOD,
                1.0,
                true,
                InputType::Destroyed,
                vec![OPTIN_EFFECT.clone()],
            ));
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 5);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-80.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // Throughput Bonus
            let process = og_process.clone().with_input(make_optional_input(
                OPTTHROUGH_GOOD,
                1.0,
                true,
                InputType::Destroyed,
                vec![OPTTHROUGH_EFFECT.clone()],
            ));
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 80.0);
            assert_eq!(result.changes.len(), 5);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-80.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&OPTTHROUGH_GOOD), Some(&-80.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&80.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // Output Bonus
            let process = og_process.clone().with_input(make_optional_input(
                OPTOUT_GOOD,
                1.0,
                true,
                InputType::Destroyed,
                vec![OPTOUT_EFFECT.clone()],
            ));
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 5);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&130.0));
            assert_eq!(result.changes.get(&OPTOUT_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // overlapping Bonii
            let process = og_process
                .clone()
                .with_input(make_optional_input(
                    OPTIN_GOOD,
                    1.0,
                    true,
                    InputType::Destroyed,
                    vec![OPTIN_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTTHROUGH_GOOD,
                    1.0,
                    true,
                    InputType::Destroyed,
                    vec![OPTTHROUGH_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTOUT_GOOD,
                    1.0,
                    true,
                    InputType::Destroyed,
                    vec![OPTOUT_EFFECT.clone()],
                ));
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 7);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTTHROUGH_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTOUT_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&162.5));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
        }

        #[test]
        fn process_other_effects_correctly() {
            let process = make_process()
                .with_input(make_optional_input(
                    CONSUMED_GOOD,
                    1.0,
                    false,
                    InputType::Destroyed,
                    vec![InputEffect::ExtraOutput(DECAY_OUTPUT, 1.0)],
                ))
                .with_input(make_optional_input(
                    FACTOR_GOOD,
                    1.0,
                    false,
                    InputType::Destroyed,
                    vec![InputEffect::BirthRate(0.5)],
                ))
                .with_effect(ProcessEffect::Development(100.0));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(CONSUMED_GOOD, 100.0);
            available.insert(FACTOR_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 5);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&CONSUMED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 2);
            assert!(result.effects.contains(&ProcessEffect::Development(10000.0)));
            assert!(result.effects.contains(&ProcessEffect::BirthRate(50.0)));
        }

        #[test]
        fn multistep_process_test() {
            let process = make_process()
                .with_input(make_input(CAPITAL_GOOD, 1.0, true, InputType::Capital))
                .with_input(make_input(FIXED_GOOD, 1.0, true, InputType::Destroyed))
                .with_input(make_optional_input(
                    OPTIN_GOOD,
                    1.0,
                    true,
                    InputType::Destroyed,
                    vec![OPTIN_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTTHROUGH_GOOD,
                    1.0,
                    true,
                    InputType::Destroyed,
                    vec![OPTTHROUGH_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTOUT_GOOD,
                    1.0,
                    true,
                    InputType::Consumed,
                    vec![OPTOUT_EFFECT.clone()],
                ))
                .with_output(ProcessOutput::new(FACTOR_GOOD, 1.0, true));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 150.0);
            available.insert(CAPITAL_GOOD, 140.0);
            available.insert(FIXED_GOOD, 190.0);
            available.insert(OPTIN_GOOD, 30.0);
            available.insert(OPTTHROUGH_GOOD, 50.0);
            available.insert(OPTOUT_GOOD, 80.0);

            let factuals = make_factuals(vec![make_good(
                OPTOUT_GOOD,
                "Consumed",
                vec![(DECAY_OUTPUT, 1.0)].into_iter().collect(),
            )]);

            // First Pass
            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 30.0);
            assert_eq!(result.changes.len(), 8);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OPTTHROUGH_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OPTOUT_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&48.75));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&30.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&30.0));
            assert_eq!(result.used_inputs.len(), 1);
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&30.0));
            assert_eq!(result.effects.len(), 0);

            // second pass, remove stuff
            for (good, change) in &result.changes {
                *available.entry(*good).or_insert(0.0) += *change;
            }
            if let Some(capital_used) = result.used_inputs.get(&CAPITAL_GOOD) {
                *available.entry(CAPITAL_GOOD).or_insert(0.0) -= *capital_used;
            }

            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 20.0);
            assert_eq!(result.changes.len(), 7);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-25.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-20.0));
            assert_eq!(result.changes.get(&OPTTHROUGH_GOOD), Some(&-20.0));
            assert_eq!(result.changes.get(&OPTOUT_GOOD), Some(&-20.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&32.5));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&20.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&20.0));
            assert_eq!(result.used_inputs.len(), 1);
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&20.0));
            assert_eq!(result.effects.len(), 0);

            // THird Pass, output bonus good next
            for (good, change) in &result.changes {
                *available.entry(*good).or_insert(0.0) += *change;
            }
            if let Some(capital_used) = result.used_inputs.get(&CAPITAL_GOOD) {
                *available.entry(CAPITAL_GOOD).or_insert(0.0) -= *capital_used;
            }

            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 30.0);
            assert_eq!(result.changes.len(), 6);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OPTOUT_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&39.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&30.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&30.0));
            assert_eq!(result.used_inputs.len(), 1);
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&30.0));
            assert_eq!(result.effects.len(), 0);

            // Fourth Pass, no bonuses left, one last one.
            for (good, change) in &result.changes {
                *available.entry(*good).or_insert(0.0) += *change;
            }
            if let Some(capital_used) = result.used_inputs.get(&CAPITAL_GOOD) {
                *available.entry(CAPITAL_GOOD).or_insert(0.0) -= *capital_used;
            }

            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 60.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-60.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-60.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&60.0));
            assert_eq!(result.changes.get(&FACTOR_GOOD), Some(&60.0));
            assert_eq!(result.used_inputs.len(), 1);
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&60.0));
            assert_eq!(result.effects.len(), 0);

            // Last Pass, should return 0 iterations.
            for (good, change) in &result.changes {
                *available.entry(*good).or_insert(0.0) += *change;
            }
            if let Some(capital_used) = result.used_inputs.get(&CAPITAL_GOOD) {
                *available.entry(CAPITAL_GOOD).or_insert(0.0) -= *capital_used;
            }

            let result = process.do_process_leg(&available, None, (1.0, 1.0, 1.0), &factuals);

            assert_eq!(result.iterations, 0.0);
            assert_eq!(result.changes.len(), 0);
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);

            // Lastly, check that our available goods have been correctly updated for sanity reasons.

            assert_eq!(available.get(&REQ_GOOD), Some(&5.0));
            assert_eq!(available.get(&FIXED_GOOD), Some(&50.0));
            assert_eq!(available.get(&OPTIN_GOOD), Some(&0.0));
            assert_eq!(available.get(&OPTTHROUGH_GOOD), Some(&0.0));
            assert_eq!(available.get(&OPTOUT_GOOD), Some(&0.0));
            assert_eq!(available.get(&OUT_GOOD), Some(&180.25));
            assert_eq!(available.get(&FACTOR_GOOD), Some(&140.0));
            assert_eq!(available.get(&DECAY_OUTPUT), Some(&80.0));
        }
    }

    mod do_process_should {
        use super::*;

        #[test]
        fn basic_process_and_target_plus_capital_and_fixed_good_check() {
            let process = make_process();

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert!(result.used_inputs.is_empty()); // confirm no capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(result.missing_goods.contains(&REQ_GOOD));

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert!(result.used_inputs.is_empty()); // confirm no capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 0);

            // Repeat, but with Capital good.
            let process =
                process.with_input(make_input(CAPITAL_GOOD, 1.0, true, InputType::Capital));

            available.insert(CAPITAL_GOOD, 100.0);

            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 1); // confirm capital used
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&100.0)); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 2);
            assert!(result.missing_goods.contains(&REQ_GOOD));
            assert!(result.missing_goods.contains(&CAPITAL_GOOD));

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 1); // confirm capital used
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&50.0)); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 0);

            // === Include Fixed Good
            let process =
                process.with_input(make_input(FIXED_GOOD, 1.0, true, InputType::Destroyed));

            available.insert(FIXED_GOOD, 100.0);

            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 3); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 1); // confirm capital used
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&100.0)); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 3);
            assert!(result.missing_goods.contains(&REQ_GOOD));
            assert!(result.missing_goods.contains(&FIXED_GOOD));
            assert!(result.missing_goods.contains(&CAPITAL_GOOD));

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 3); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 1); // confirm capital used
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&50.0)); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 0);
        }

        #[test]
        fn process_with_factor() {
            // === Incluide Factor (and check it's exclusion cause failure)
            let process =
                make_process().with_input(make_input(FACTOR_GOOD, 1.0, true, InputType::Factor));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            let factuals = make_factuals(vec![]);

            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 0.0);
            assert_eq!(result.changes.len(), 0); // only req and out should be changed
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(
                result.missing_goods.contains(&FACTOR_GOOD),
                "Factor input should be missing"
            );

            // Actually add the factor in.
            available.insert(FACTOR_GOOD, 1.0);

            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(
                result.missing_goods.contains(&REQ_GOOD),
                "Required Good should be missing"
            );

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 0);
        }

        #[test]
        fn process_with_consumed_good() {
            let process = make_process().with_input(make_input(
                CONSUMED_GOOD,
                1.0,
                true,
                InputType::Consumed,
            ));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(CONSUMED_GOOD, 100.0);

            let factuals = make_factuals(vec![make_good(
                CONSUMED_GOOD,
                "Consumed",
                [(DECAY_OUTPUT, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(),
            )]);
            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&CONSUMED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 4); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&CONSUMED_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
        }

        #[test]
        fn process_with_optional_with_no_optionals_given() {
            let process = make_process().with_input(make_optional_input(
                OPTIN_GOOD,
                1.0,
                true,
                InputType::Destroyed,
                vec![OPTIN_EFFECT.clone()],
            ));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(
                result.missing_goods.contains(&REQ_GOOD),
                "Missing required good."
            );

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0);
            assert_eq!(result.changes.len(), 2); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 0);
        }

        #[test]
        fn insufficient_inputs_reduce_output() {
            let process = make_process()
                .with_input(make_input(CAPITAL_GOOD, 1.0, true, InputType::Capital))
                .with_input(make_input(FIXED_GOOD, 1.0, true, InputType::Destroyed));
            let mut available = HashMap::default();

            available.insert(REQ_GOOD, 100.0);
            available.insert(CAPITAL_GOOD, 30.0);
            available.insert(FIXED_GOOD, 130.0);

            let factuals = make_factuals(vec![]);
            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 30.0);
            assert_eq!(result.changes.len(), 3); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&30.0));
            assert_eq!(result.used_inputs.len(), 1); // confirm capital used
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&30.0)); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(
                result.missing_goods.contains(&CAPITAL_GOOD),
                "Missing required good."
            );

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 30.0);
            assert_eq!(result.changes.len(), 3); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-30.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&30.0));
            assert_eq!(result.used_inputs.len(), 1); // confirm capital used
            assert_eq!(result.used_inputs.get(&CAPITAL_GOOD), Some(&30.0)); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(
                result.missing_goods.contains(&CAPITAL_GOOD),
                "Missing required good."
            );
        }

        #[test]
        fn optional_input_gives_proportional_bonus() {
            let process = make_process().with_input(make_optional_input(
                OPTIN_GOOD,
                1.0,
                true,
                InputType::Destroyed,
                vec![OPTIN_EFFECT.clone()],
            ));
            let mut available = HashMap::default();

            available.insert(REQ_GOOD, 100.0);
            available.insert(OPTIN_GOOD, 50.0); // only half the optional provided

            let factuals = make_factuals(vec![]);
            let result = process.do_process(&available, None, &factuals);

            // Check Results
            assert_eq!(result.iterations, 110.0); // should be a 10% boost from the optional
            assert_eq!(result.changes.len(), 3); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&110.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 1);
            assert!(
                result.missing_goods.contains(&REQ_GOOD),
                "Missing required good."
            );

            let result = process.do_process(&available, Some(50.0), &factuals);

            // Check Results
            assert_eq!(result.iterations, 50.0); // should be a 10% boost from the optional
            assert_eq!(result.changes.len(), 3); // only req and out should be changed
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-40.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-50.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&50.0));
            assert_eq!(result.used_inputs.len(), 0); // confirm capital used
            assert!(result.effects.is_empty()); // confirm no stray effects.
            assert_eq!(result.missing_goods.len(), 0);
        }

        #[test]
        fn skill_fed_once_returns_the_bonus_and_the_flat_output() {
            let skill = 40;
            let process = Process::new(1, "practice", 0)
                .with_input(make_input(REQ_GOOD, 1.0, true, InputType::Destroyed))
                .with_input(make_optional_input(
                    skill,
                    1.0,
                    true,
                    InputType::Destroyed,
                    vec![InputEffect::ExtraOutput(skill, 1.1)],
                ))
                .with_output(ProcessOutput::new(OUT_GOOD, 1.0, true))
                .with_output(ProcessOutput::new(skill, 0.01, true));
            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 2.0);
            available.insert(skill, 1.0);

            let result = process.do_process(&available, Some(2.0), &make_factuals(vec![]));

            // One skill is fed on the first leg. The second leg still runs.
            assert_eq!(result.iterations, 2.0);
            assert_eq!(result.spent.get(&skill), Some(&1.0));
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-2.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&2.0));
            // 1.1 back for the 1 fed, plus 0.01 on each of the two runs.
            assert!((result.changes[&skill] - 0.12).abs() < 1e-12);
        }

        #[test]
        fn efficiency_modifiers_alone_and_stacked() {
            // extra goods for testing purposes
            let throughput_factor = 33;
            let output_factor = 34;
            let factor_throughput_bonus = 0.25;
            let factor_output_bonus = 0.2;
            // Base process (no bonuses)
            let base = make_process()
                .with_input(make_input(FIXED_GOOD, 1.0, true, InputType::Destroyed))
                .with_input(make_optional_input(
                    OPTIN_GOOD,
                    1.0,
                    false,
                    InputType::Destroyed,
                    vec![OPTIN_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTOUT_GOOD,
                    1.0,
                    false,
                    InputType::Destroyed,
                    vec![OPTOUT_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    OPTTHROUGH_GOOD,
                    1.0,
                    false,
                    InputType::Destroyed,
                    vec![OPTTHROUGH_EFFECT.clone()],
                ))
                .with_input(make_optional_input(
                    FACTOR_GOOD,
                    1.0,
                    false,
                    InputType::Factor,
                    vec![InputEffect::Input(0.2)],
                ))
                .with_input(make_optional_input(
                    throughput_factor,
                    1.0,
                    false,
                    InputType::Factor,
                    vec![InputEffect::Throughput(factor_throughput_bonus)],
                ))
                .with_input(make_optional_input(
                    output_factor,
                    1.0,
                    false,
                    InputType::Factor,
                    vec![InputEffect::Output(factor_output_bonus)],
                ))
                .with_output(ProcessOutput::new(DECAY_OUTPUT, 1.0, true));

            let mut available = HashMap::default();
            available.insert(REQ_GOOD, 100.0);
            available.insert(FIXED_GOOD, 100.0);

            let factuals = make_factuals(vec![]);

            // baseline, no bonuses
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 2);
            assert!(result.missing_goods.contains(&REQ_GOOD));
            assert!(result.missing_goods.contains(&FIXED_GOOD));

            // input bonus factor
            available.insert(FACTOR_GOOD, 1.0);
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-80.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&100.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 1);
            assert!(result.missing_goods.contains(&FIXED_GOOD));

            // plus throughput factor
            available.insert(throughput_factor, 1.0);
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&125.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 2);
            assert!(result.missing_goods.contains(&REQ_GOOD));
            assert!(result.missing_goods.contains(&FIXED_GOOD));

            // plus output factor
            available.insert(output_factor, 1.0);
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 4);
            assert_eq!(result.changes.get(&REQ_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&150.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 2);
            assert!(result.missing_goods.contains(&REQ_GOOD));
            assert!(result.missing_goods.contains(&FIXED_GOOD));

            // plus input bonus optional
            available.insert(OPTIN_GOOD, 100.0);
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 5);
            assert!((result.changes.get(&REQ_GOOD).unwrap() + 75.0).abs() < 0.01);
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&150.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 1);
            assert!(result.missing_goods.contains(&FIXED_GOOD));

            // plus throughput optional
            available.insert(OPTTHROUGH_GOOD, 100.0);
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 6);
            assert!((result.changes.get(&REQ_GOOD).unwrap() + 90.0).abs() < 0.01);
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTTHROUGH_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert!((result.changes.get(&OUT_GOOD).unwrap() - 180.0).abs() < 0.01);
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 1);
            assert!(result.missing_goods.contains(&FIXED_GOOD));

            // plus output optional
            available.insert(OPTOUT_GOOD, 100.0);
            let result = base.do_process(&available, None, &factuals);

            assert_eq!(result.iterations, 100.0);
            assert_eq!(result.changes.len(), 7);
            assert!((result.changes.get(&REQ_GOOD).unwrap() + 90.0).abs() < 0.01);
            assert_eq!(result.changes.get(&FIXED_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTIN_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTTHROUGH_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&OPTOUT_GOOD), Some(&-100.0));
            assert_eq!(result.changes.get(&DECAY_OUTPUT), Some(&100.0));
            assert_eq!(result.changes.get(&OUT_GOOD), Some(&225.0));
            assert_eq!(result.used_inputs.len(), 0);
            assert_eq!(result.effects.len(), 0);
            assert_eq!(result.missing_goods.len(), 1);
            assert!(result.missing_goods.contains(&FIXED_GOOD));
        }
    }

    /// # Load From Toml Reads Labor And Industrial
    ///
    /// A labor tag marks the process labor. An industrial tag is stored.
    /// An omitted list stays empty.
    #[test]
    fn load_from_toml_reads_labor_and_industrial() {
        let loaded = Process::load_from_toml(
            r#"
[[processes]]
id = 7
name = "farmhand labor"
tags = ["labor"]
inputs = [{ good = 0, amount = 1.0 }]
outputs = [{ good = 1, amount = 0.5 }]

[[processes]]
id = 8
name = "agribusiness"
tags = ["industrial"]
outputs = [{ good = 1, amount = 1.0 }]

[[processes]]
id = 9
name = "plain"
outputs = [{ good = 1, amount = 1.0 }]
"#,
            &HashMap::default(),
        )
        .expect("tags");
        assert!(loaded[&7].is_labor());
        assert!(loaded[&8]
            .process_tags
            .iter()
            .any(|tag| matches!(tag, ProcessTag::Industrial)));
        assert!(loaded[&9].process_tags.is_empty());
    }

    #[test]
    fn load_a_subsistence_process_and_reject_one_with_no_time_or_a_labor_tag() {
        let loaded = Process::load_from_toml(
            r#"
[[processes]]
id = 7
name = "subsist grain"
tags = ["subsistence"]
inputs = [{ good = 0, amount = 0.25 }]
outputs = [{ good = 1, amount = 5.0 }]
"#,
            &HashMap::default(),
        )
        .expect("subsistence");
        assert!(loaded[&7].is_subsistence());
        assert!(!loaded[&7].is_craft());
        // Complexity no longer marks subsistence.
        let cottage = Process::new(8, "cottage", 0)
            .with_complexity(0.25)
            .with_input(ProcessInput::new(crate::game::good::TIME, 1.0, false, InputType::Destroyed, false));
        assert!(!cottage.is_subsistence());
        assert!(cottage.is_craft());
        for (text, word) in [
            (
                r#"
[[processes]]
id = 7
name = "no time"
tags = ["subsistence"]
outputs = [{ good = 1, amount = 5.0 }]
"#,
                "time",
            ),
            (
                r#"
[[processes]]
id = 7
name = "labor"
tags = ["subsistence", "labor"]
inputs = [{ good = 0, amount = 0.25 }]
outputs = [{ good = 1, amount = 5.0 }]
"#,
                "labor",
            ),
        ] {
            match Process::load_from_toml(text, &HashMap::default()) {
                Err(super::ProcessLoadError::Invalid(msg)) => assert!(msg.contains(word), "{msg}"),
                other => panic!("expected an invalid process, got {other:?}"),
            }
        }
    }
}

#[cfg(test)]
mod fit_removal_should {
    use super::fit_removal;

    #[test]
    fn trim_a_rounding_overshoot_to_the_stack() {
        // The overdraw seen in play: one ulp over 62.06 time.
        let held = 6.206494855340103e1;
        let (spent, used) = fit_removal(6.206494855340104e1, 0.0, held);
        assert_eq!(spent, held);
        assert_eq!(used, 0.0);
        let (spent, used) = fit_removal(3.0, 1.0 + 1e-12, 4.0);
        assert!(spent + used <= 4.0);
        assert!(spent > 2.999 && used > 0.999);
    }

    #[test]
    fn leave_a_take_that_fits_or_a_real_overdraw() {
        assert_eq!(fit_removal(2.0, 1.0, 4.0), (2.0, 1.0));
        assert_eq!(fit_removal(5.0, 0.0, 4.0), (5.0, 0.0));
    }

    #[test]
    fn never_overshoots_held_when_splitting_spent_and_used() {
        // Values where naive (held - used) + used rounds up to held + 1 ulp.
        let held = 921.5275135263299_f64;
        let used_in = 375.0512073695581_f64;
        let spent_in = (held - used_in) + 1e-11;
        let (spent, used) = fit_removal(spent_in, used_in, held);
        assert!(spent + used <= held, "sum {} exceeded held {}", spent + used, held);
        assert!((held - spent) - used >= 0.0, "two-step subtract went negative");
    }
}


#[cfg(test)]
mod bucket_should {
    use crate::game::util::{HashMap, HashSet};

    use super::{fold_bucket_claims, split_units, InputType, Process, ProcessInput, ProcessLoadError, ProcessOutput};
    use crate::game::config::ProcessConfig;
    use crate::game::factuals::{Factuals, FactualsLoadError};
    use crate::game::good::{Good, TIME};
    use crate::game::market::{Market, MarketGood};

    const WOOD: usize = 1;
    const IRON: usize = 2;
    const BRONZE: usize = 3;
    const MADE: usize = 4;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            tags: HashSet::default(),
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 1.0,
            volume: 1.0,
            categories: vec![],
            storage: Default::default(),
        }
    }

    /// Time, three tools that wear 0.10, 0.02 and 0.05 a run, and an output.
    fn world() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.goods.insert(TIME, good(TIME, 0.0));
        factuals.goods.insert(WOOD, good(WOOD, 0.10));
        factuals.goods.insert(IRON, good(IRON, 0.02));
        factuals.goods.insert(BRONZE, good(BRONZE, 0.05));
        factuals.goods.insert(MADE, good(MADE, 0.0));
        factuals
    }

    /// A tool slot of wood, iron and bronze tools, one a run.
    fn tools(optional: bool) -> ProcessInput {
        ProcessInput::new(WOOD, 1.0, false, InputType::Capital, optional).with_bucket(vec![WOOD, IRON, BRONZE])
    }

    #[test]
    fn lead_by_the_first_member_in_draw_order_with_units() {
        let slot = tools(true);
        // Nothing held leaves the current good, the first in draw order.
        assert_eq!(slot.lead_by(|_| 0.0), WOOD);
        // Iron and bronze held: iron comes first after wood.
        assert_eq!(slot.lead_by(|good| if good == WOOD { 0.0 } else { 1.0 }), IRON);
        assert_eq!(slot.lead_by(|good| if good == BRONZE { 1.0 } else { 0.0 }), BRONZE);
        // The current good leads whenever it is held.
        assert_eq!(slot.lead_by(|_| 1.0), WOOD);
    }

    /// One time and a required tool make one good.
    fn tooled() -> Process {
        Process::new(1, "tooled", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(tools(false))
            .with_output(ProcessOutput::new(MADE, 1.0, false))
    }

    #[test]
    fn run_a_bucket_slot_on_any_mix_of_its_members() {
        // One wood and two iron tools cover three runs. The current good,
        // wood, is taken first.
        let factuals = world();
        let process = tooled();
        let inputs = [(TIME, 10.0), (WOOD, 1.0), (IRON, 2.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        let result = process.do_process(&inputs, None, &factuals);
        near(result.iterations, 3.0);
        near(result.used_inputs[&WOOD], 1.0);
        near(result.used_inputs[&IRON], 2.0);
        let result = process.do_process(&inputs, Some(1.0), &factuals);
        near(result.used_inputs[&WOOD], 1.0);
        assert!(!result.used_inputs.contains_key(&IRON), "{:?}", result.used_inputs);
        // With no member held the slot is missing, named by its current good.
        let result = process.do_process(&[(TIME, 10.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.iterations, 0.0);
        assert_eq!(result.missing_goods, vec![WOOD]);
    }

    #[test]
    fn keep_a_one_good_slot_as_it_was() {
        let input = ProcessInput::new(WOOD, 1.0, false, InputType::Capital, false);
        assert!(!input.is_bucket());
        assert_eq!(input.members(), &[WOOD]);
        assert_eq!(input.draw_order().collect::<Vec<_>>(), vec![WOOD]);
        assert_eq!(input.pick_member(|_| Some(1.0), 0.0), WOOD);
        // A bucket of one is a plain slot.
        let input = ProcessInput::new(IRON, 1.0, false, InputType::Capital, false).with_bucket(vec![WOOD]);
        assert!(!input.is_bucket());
        assert_eq!(input.good, WOOD);
    }

    #[test]
    fn pick_the_cheapest_member_the_first_on_a_tie() {
        let slot = tools(true);
        let price = |wood: f64, iron: f64, bronze: f64| {
            move |good: usize| Some(match good { WOOD => wood, IRON => iron, _ => bronze })
        };
        assert_eq!(slot.pick_member(price(1.0, 0.5, 0.8), 0.0), IRON);
        assert_eq!(slot.pick_member(price(1.0, 0.5, 0.5), 0.0), IRON);
        // A member no one can supply is never picked.
        let unsold = |good: usize| if good == IRON { None } else { Some(if good == WOOD { 1.0 } else { 0.9 }) };
        assert_eq!(slot.pick_member(unsold, 0.0), BRONZE);
    }

    #[test]
    fn hold_the_current_member_inside_the_switch_margin() {
        // Iron at 0.95 of wood is not 10% cheaper, so wood stays. At 0.85
        // it is, so the slot moves to iron.
        let slot = tools(true);
        let cost = |iron: f64| move |good: usize| Some(match good { WOOD => 1.0, IRON => iron, _ => 2.0 });
        assert_eq!(slot.pick_member(cost(0.95), 0.1), WOOD);
        assert_eq!(slot.pick_member(cost(0.85), 0.1), IRON);
        // A current good no one can supply gives way to any member that can be had.
        let gone = |good: usize| match good { WOOD => None, IRON => Some(5.0), _ => Some(4.0) };
        assert_eq!(slot.pick_member(gone, 0.1), BRONZE);
        // With no member to be had the current good stays.
        assert_eq!(slot.pick_member(|_| None, 0.1), WOOD);
    }

    #[test]
    fn cost_capital_members_by_their_wear() {
        // Iron costs twice wood but wears a fifth as fast, so a run on it
        // costs less: 2 x 0.02 against 1 x 0.10. A spent slot pays full
        // price, so there wood is cheaper.
        let capital = tools(true);
        near(capital.unit_cost(2.0, 0.02, 0.01), 0.04);
        near(capital.unit_cost(1.0, 0.10, 0.01), 0.10);
        // Wear is never below the floor.
        near(capital.unit_cost(2.0, 0.0, 0.01), 0.02);
        let spent = ProcessInput::new(WOOD, 1.0, false, InputType::Destroyed, false).with_bucket(vec![WOOD, IRON]);
        near(spent.unit_cost(2.0, 0.02, 0.01), 2.0);
    }

    /// A market selling wood at 1, iron at 2 and bronze at 1.2, every tool
    /// offered.
    fn tool_market() -> Market {
        let mut market = Market::new(1);
        market.set_amv(WOOD, 1.0);
        market.set_amv(IRON, 2.0);
        market.set_amv(BRONZE, 1.2);
        for good in [WOOD, IRON, BRONZE] {
            let mut row = MarketGood::new();
            row.offered = 5.0;
            market.goods.insert(good, row);
        }
        market
    }

    #[test]
    fn leave_output_alone_for_a_required_bucket_with_efficiency_and_no_effect() {
        // Bronze has efficiency 2, but the required slot has no effect for
        // it to scale, so every run puts out 1.
        let factuals = world();
        let mut process = tooled();
        process.inputs[1] = tools(false).with_efficiency(vec![1.0, 1.0, 2.0]);
        let inputs = [(TIME, 10.0), (WOOD, 2.0), (BRONZE, 2.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        let result = process.do_process(&inputs, Some(4.0), &factuals);
        near(result.iterations, 4.0);
        near(result.changes[&MADE], 4.0);
        let result = process.do_process(&[(TIME, 10.0), (BRONZE, 3.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.iterations, 3.0);
        near(result.changes[&MADE], 3.0);
        // With no efficiency given every member is 1.
        assert_eq!(tooled().inputs[1].member_efficiency(BRONZE), 1.0);
    }

    #[test]
    fn scale_an_optional_tool_s_bonus_by_its_efficiency() {
        // The optional tool adds half again. Bronze at 1.5 adds 0.75, so a
        // run on it puts out 1.75.
        let factuals = world();
        let process = Process::new(1, "helped", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(tools(true).with_efficiency(vec![1.0, 1.0, 1.5]).with_optional(super::InputEffect::Output(0.5)))
            .with_output(ProcessOutput::new(MADE, 1.0, false));
        let result = process.do_process(&[(TIME, 1.0), (BRONZE, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.changes[&MADE], 1.75);
        let result = process.do_process(&[(TIME, 1.0), (WOOD, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.changes[&MADE], 1.5);
        // A wood and a bronze tool serve one run each, in draw order.
        let result = process.do_process(&[(TIME, 2.0), (WOOD, 1.0), (BRONZE, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.iterations, 2.0);
        near(result.changes[&MADE], 3.25);
        near(result.used_inputs[&WOOD], 1.0);
        near(result.used_inputs[&BRONZE], 1.0);
    }

    #[test]
    fn scale_a_throughput_bonus_by_the_member_s_efficiency() {
        // A 0.2 throughput bonus on bronze at 1.5 is 0.3: a run takes 1.3
        // time and puts out 1.3.
        near(match super::InputEffect::Throughput(0.2).scaled(1.5) {
            super::InputEffect::Throughput(v) => v,
            _ => f64::NAN,
        }, 0.3);
        let factuals = world();
        let process = Process::new(1, "faster", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(tools(true).with_efficiency(vec![1.0, 1.0, 1.5]).with_optional(super::InputEffect::Throughput(0.2)))
            .with_output(ProcessOutput::new(MADE, 1.0, false));
        let result = process.do_process(&[(TIME, 1.3), (BRONZE, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.iterations, 1.0);
        near(result.changes[&MADE], 1.3);
        near(result.changes[&TIME], -1.3);
        // Wood at 1 keeps the bonus at 0.2.
        let result = process.do_process(&[(TIME, 1.2), (WOOD, 1.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>(), None, &factuals);
        near(result.iterations, 1.0);
        near(result.changes[&MADE], 1.2);
    }

    #[test]
    fn pick_the_member_with_the_lowest_cost_per_unit_of_benefit() {
        // Per run: wood 0.10, iron 0.04, bronze 0.06. On a slot whose
        // effect bronze doubles, bronze costs 0.03 per unit of benefit and
        // beats iron.
        let mut factuals = world();
        let mut process = tooled();
        process.inputs[1] = tools(true).with_efficiency(vec![1.0, 1.0, 2.0]).with_optional(super::InputEffect::Output(0.5));
        factuals.processes.insert(1, process);
        let mut market = tool_market();
        factuals.pick_bucket_goods(&market, 1);
        assert_eq!(factuals.processes[&1].inputs[1].good, BRONZE);
        // At 1.8 bronze costs 0.045 per unit of benefit, and iron wins.
        market.set_amv(BRONZE, 1.8);
        factuals.pick_bucket_goods(&market, 2);
        assert_eq!(factuals.processes[&1].inputs[1].good, IRON);
        // A required slot has no effect for efficiency to scale, so it
        // ranks by cost alone and iron wins at bronze's 1.2.
        let mut factuals = world();
        let mut process = tooled();
        process.inputs[1] = tools(false).with_efficiency(vec![1.0, 1.0, 2.0]);
        factuals.processes.insert(1, process);
        factuals.pick_bucket_goods(&tool_market(), 1);
        assert_eq!(factuals.processes[&1].inputs[1].good, IRON);
    }

    #[test]
    fn load_member_efficiency_and_reject_a_list_that_does_not_fit() {
        let goods = world().goods;
        let load = |slot: &str| {
            Process::load_from_toml(
                &format!("[[processes]]\nid = 1\nname = \"tooled\"\ninputs = [{{ good = 0, amount = 1.0 }}, {slot}]\noutputs = [{{ good = 4, amount = 1.0 }}]\n"),
                &goods,
            )
        };
        let loaded = load("{ bucket = [1, 2, 3], efficiency = [1.0, 1.25, 1.5], amount = 1.0, type = \"capital\" }").expect("efficiency");
        let slot = &loaded[&1].inputs[1];
        assert_eq!(slot.efficiency, vec![1.0, 1.25, 1.5]);
        assert_eq!(slot.member_efficiency(IRON), 1.25);
        assert_eq!(slot.member_efficiency(MADE), 1.0);
        let plain = load("{ bucket = [1, 2, 3], amount = 1.0, type = \"capital\" }").expect("plain");
        assert!(plain[&1].inputs[1].efficiency.is_empty());
        for slot in [
            "{ bucket = [1, 2, 3], efficiency = [1.0, 2.0], amount = 1.0, type = \"capital\" }",
            "{ bucket = [1, 2, 3], efficiency = [1.0, 0.0, 1.0], amount = 1.0, type = \"capital\" }",
            "{ good = 1, efficiency = [2.0], amount = 1.0, type = \"capital\" }",
        ] {
            assert!(matches!(load(slot), Err(ProcessLoadError::Invalid(_))), "{slot}");
        }
    }

    #[test]
    fn never_pick_or_seek_a_member_the_market_has_not_unlocked() {
        // Iron wears least a run, but it is locked behind tech 7, so the
        // slot takes bronze and asks nothing of iron.
        let mut factuals = world();
        factuals.processes.insert(1, tooled());
        let smelt = Process::new(20, "smelt", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(IRON, 1.0, false));
        factuals.processes.insert(20, smelt);
        crate::game::techtree::lock_behind(&mut factuals, 7, &[20], &[IRON]);
        let mut market = tool_market();
        market.goods.get_mut(&WOOD).unwrap().sought = 4.0;
        factuals.pick_bucket_goods(&market, 1);
        let slot = &factuals.processes[&1].inputs[1];
        assert_eq!(slot.good, BRONZE);
        assert!(slot.split.iter().all(|&(good, _)| good != IRON), "{:?}", slot.split);
        // Once the market knows tech 7, iron wins.
        market.tech.unlocked.insert(7);
        factuals.pick_bucket_goods(&market, 2);
        assert_eq!(factuals.processes[&1].inputs[1].good, IRON);
    }

    /// A tool slot of iron and bronze tools only, as the machine shop's
    /// slot takes only steel and machine tools.
    fn iron_or_bronze() -> Process {
        Process::new(1, "machine shop", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(IRON, 1.0, false, InputType::Capital, false).with_bucket(vec![IRON, BRONZE]))
            .with_output(ProcessOutput::new(MADE, 1.0, false))
    }

    #[test]
    fn move_a_locked_current_good_to_an_open_member() {
        // Iron, the current good, is locked behind tech 7 and bronze is
        // open. No one offers bronze, so it does not qualify, but the slot
        // still moves to it rather than keep locked iron.
        let mut factuals = world();
        factuals.processes.insert(1, iron_or_bronze());
        let smelt = Process::new(20, "smelt", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(IRON, 1.0, false));
        factuals.processes.insert(20, smelt);
        crate::game::techtree::lock_behind(&mut factuals, 7, &[20], &[IRON]);
        let mut market = tool_market();
        market.goods.get_mut(&BRONZE).unwrap().offered = 0.0;
        factuals.pick_bucket_goods(&market, 1);
        assert_eq!(factuals.processes[&1].inputs[1].good, BRONZE);
        // With bronze offered, it qualifies and takes the slot as well.
        market.goods.get_mut(&BRONZE).unwrap().offered = 5.0;
        factuals.processes.get_mut(&1).unwrap().inputs[1].good = IRON;
        factuals.pick_bucket_goods(&market, 2);
        assert_eq!(factuals.processes[&1].inputs[1].good, BRONZE);
    }

    #[test]
    fn keep_a_locked_current_good_only_when_every_member_is_locked() {
        // Iron and bronze are both locked, so the current good stays iron,
        // and no locked member is split any demand.
        let mut factuals = world();
        factuals.processes.insert(1, iron_or_bronze());
        for (id, made) in [(20, IRON), (21, BRONZE)] {
            let make = Process::new(id, "make", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(made, 1.0, false));
            factuals.processes.insert(id, make);
        }
        crate::game::techtree::lock_behind(&mut factuals, 7, &[20, 21], &[IRON, BRONZE]);
        let mut market = tool_market();
        market.goods.get_mut(&IRON).unwrap().sought = 4.0;
        factuals.pick_bucket_goods(&market, 1);
        let slot = &factuals.processes[&1].inputs[1];
        assert_eq!(slot.good, IRON);
        assert!(slot.split.is_empty(), "{:?}", slot.split);
        assert!(crate::game::pop::is_locked_bucket_current(&factuals, &market, IRON));
        // Once the market knows tech 7, the slot seeks its members again.
        market.tech.unlocked.insert(7);
        factuals.pick_bucket_goods(&market, 2);
        assert!(!crate::game::pop::is_locked_bucket_current(&factuals, &market, factuals.processes[&1].inputs[1].good));
    }

    #[test]
    fn pick_the_member_with_the_lowest_wear_a_run_each_day() {
        // Per run: wood 0.10, iron 0.04, bronze 0.06. Iron wins.
        let mut factuals = world();
        factuals.processes.insert(1, tooled());
        let market = tool_market();
        factuals.pick_bucket_goods(&market, 1);
        assert_eq!(factuals.processes[&1].inputs[1].good, IRON);
        // A tool no one offers or trades cannot be the current good.
        let mut factuals = world();
        factuals.processes.insert(1, tooled());
        let mut market = tool_market();
        market.goods.get_mut(&IRON).unwrap().offered = 0.0;
        factuals.pick_bucket_goods(&market, 1);
        assert_eq!(factuals.processes[&1].inputs[1].good, BRONZE);
    }

    #[test]
    fn send_a_capped_share_of_demand_to_a_cheaper_member() {
        // Per run: wood 0.10, iron 0.04, bronze 0.06. 1000 bronze was
        // sought, no one sells iron and 5 bronze is offered. Neither cap
        // covers 1000, so wood stays the current good. Iron gets the 3
        // probe units and bronze 5 x 1.1 + 3 = 8.5, cheapest first.
        let mut factuals = world();
        factuals.processes.insert(1, tooled());
        let mut market = tool_market();
        market.goods.get_mut(&IRON).unwrap().offered = 0.0;
        market.goods.get_mut(&BRONZE).unwrap().sought = 1000.0;
        factuals.pick_bucket_goods(&market, 7);
        let slot = &factuals.processes[&1].inputs[1];
        assert_eq!(slot.good, WOOD);
        assert_eq!(slot.split.len(), 2);
        assert_eq!(slot.split[0].0, IRON);
        near(slot.split[0].1, 3.0 / 1000.0);
        assert_eq!(slot.split[1].0, BRONZE);
        near(slot.split[1].1, 8.5 / 1000.0);
        assert_eq!(factuals.bucket_salt, 7);
        // Iron's share grows with its supply: 10 offered, 14 units.
        market.goods.get_mut(&IRON).unwrap().offered = 10.0;
        factuals.pick_bucket_goods(&market, 8);
        let slot = &factuals.processes[&1].inputs[1];
        assert_eq!(slot.good, WOOD);
        near(slot.split[0].1, 14.0 / 1000.0);
        // With 1000 offered iron can take the whole slot, and nothing is
        // cheaper than it.
        market.goods.get_mut(&IRON).unwrap().offered = 1000.0;
        factuals.pick_bucket_goods(&market, 9);
        let slot = &factuals.processes[&1].inputs[1];
        assert_eq!(slot.good, IRON);
        assert!(slot.split.is_empty());
    }

    #[test]
    fn split_a_gap_into_whole_units_for_a_few_buyers() {
        // A share of 0.003 of a one unit gap: about 3 buyers in 1000 take
        // a whole unit, the rest take none.
        let split = [(IRON, 0.003)];
        let mut total = 0.0;
        for buyer in 0..10_000u64 {
            for (good, units) in split_units(&split, 1.0, 1.0, buyer, 5) {
                assert_eq!(good, IRON);
                near(units, 1.0);
                total += units;
            }
        }
        assert!((10.0..=60.0).contains(&total), "{total}");
        // The same buyer and day always draw the same.
        assert_eq!(split_units(&split, 1.0, 1.0, 42, 5), split_units(&split, 1.0, 1.0, 42, 5));
        // Members never take more than the gap together.
        let greedy = [(IRON, 0.9), (BRONZE, 0.9)];
        for buyer in 0..100u64 {
            let taken: f64 = split_units(&greedy, 2.0, 1.0, buyer, 1).iter().map(|part| part.1).sum();
            assert!(taken <= 2.0 + 1e-9, "{taken}");
        }
        assert!(split_units(&split, 0.0, 1.0, 1, 1).is_empty());
        assert!(split_units(&[], 5.0, 1.0, 1, 1).is_empty());
    }

    #[test]
    fn draw_a_slot_from_its_current_good_then_the_rest_in_data_order() {
        let mut slot = tools(false);
        assert_eq!(slot.draw_order().collect::<Vec<_>>(), vec![WOOD, IRON, BRONZE]);
        slot.good = IRON;
        assert_eq!(slot.draw_order().collect::<Vec<_>>(), vec![IRON, WOOD, BRONZE]);
        slot.good = BRONZE;
        assert_eq!(slot.draw_order().collect::<Vec<_>>(), vec![BRONZE, WOOD, IRON]);
    }

    #[test]
    fn give_way_when_the_current_good_has_no_supply() {
        // Wood costs 0.01 a run but no one offers or trades it, so the slot
        // moves to the cheapest member that is supplied: iron at 0.04.
        let mut factuals = world();
        factuals.processes.insert(1, tooled());
        let mut market = tool_market();
        market.set_amv(WOOD, 0.1);
        market.goods.get_mut(&WOOD).unwrap().offered = 0.0;
        factuals.pick_bucket_goods(&market, 1);
        assert_eq!(factuals.processes[&1].inputs[1].good, IRON);
    }

    #[test]
    fn ask_for_nothing_extra_when_nothing_was_sought() {
        // Iron is cheapest and unsupplied, but with no demand there is
        // nothing to split.
        let mut factuals = world();
        factuals.processes.insert(1, tooled());
        let mut market = tool_market();
        market.goods.get_mut(&IRON).unwrap().offered = 0.0;
        factuals.pick_bucket_goods(&market, 1);
        let slot = &factuals.processes[&1].inputs[1];
        assert_eq!(slot.good, BRONZE);
        assert!(slot.split.is_empty(), "{:?}", slot.split);
    }

    #[test]
    fn pick_the_same_good_for_every_slot_whatever_order_they_were_added() {
        let mut ascending = world();
        let mut descending = world();
        for id in 1..=8 {
            let process = |id: usize| {
                Process::new(id, "tooled", 0)
                    .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                    .with_input(tools(false))
                    .with_output(ProcessOutput::new(MADE, 1.0, false))
            };
            ascending.processes.insert(id, process(id));
            descending.processes.insert(9 - id, process(9 - id));
        }
        let mut market = tool_market();
        market.goods.get_mut(&BRONZE).unwrap().sought = 40.0;
        ascending.pick_bucket_goods(&market, 3);
        descending.pick_bucket_goods(&market, 3);
        for id in 1..=8 {
            // Neither cheaper member's cap covers 40, so wood stays and both get a share.
            assert_eq!(ascending.processes[&id].inputs[1].good, WOOD);
            assert_eq!(ascending.processes[&id].inputs[1].split.len(), 2);
            assert_eq!(ascending.processes[&id].inputs[1].good, descending.processes[&id].inputs[1].good);
            assert_eq!(ascending.processes[&id].inputs[1].split, descending.processes[&id].inputs[1].split);
        }
    }

    #[test]
    fn reject_process_config_values_out_of_bounds() {
        use crate::game::config::GameConfig;
        assert!(GameConfig::default().validate().is_ok());
        for edit in [
            (|config: &mut ProcessConfig| config.bucket_switch_margin = 1.0) as fn(&mut ProcessConfig),
            |config| config.bucket_switch_margin = -0.1,
            |config| config.bucket_switch_margin = f64::NAN,
            |config| config.bucket_probe_units = -1.0,
            |config| config.bucket_probe_share = f64::INFINITY,
        ] {
            let mut config = GameConfig::default();
            edit(&mut config.process);
            assert!(config.validate().is_err(), "{:?}", config.process);
        }
    }

    #[test]
    fn load_a_bucket_and_reject_a_shared_or_timed_member() {
        let goods = world().goods;
        let loaded = Process::load_from_toml(
            r#"
[[processes]]
id = 1
name = "tooled"
inputs = [{ good = 0, amount = 1.0 }, { bucket = [1, 2, 3], amount = 1.0, type = "capital" }]
outputs = [{ good = 4, amount = 1.0 }]
"#,
            &goods,
        )
        .expect("bucket");
        let input = &loaded[&1].inputs[1];
        assert!(input.is_bucket());
        assert_eq!(input.good, WOOD);
        assert_eq!(input.members(), &[WOOD, IRON, BRONZE]);
        let shared = Process::load_from_toml(
            r#"
[[processes]]
id = 1
name = "shared"
inputs = [{ good = 2, amount = 1.0 }, { bucket = [1, 2], amount = 1.0, type = "capital" }]
outputs = [{ good = 4, amount = 1.0 }]
"#,
            &goods,
        );
        assert!(shared.is_ok(), "duplicate goods across slots are allowed: {shared:?}");
        let timed = Process::load_from_toml(
            r#"
[[processes]]
id = 1
name = "timed"
inputs = [{ bucket = [0, 1], amount = 1.0, type = "capital" }]
outputs = [{ good = 4, amount = 1.0 }]
"#,
            &goods,
        );
        assert!(matches!(timed, Err(ProcessLoadError::Invalid(_))), "{timed:?}");
        let both = Process::load_from_toml(
            r#"
[[processes]]
id = 1
name = "both"
inputs = [{ good = 1, bucket = [2, 3], amount = 1.0, type = "capital" }]
outputs = [{ good = 4, amount = 1.0 }]
"#,
            &goods,
        );
        assert!(matches!(both, Err(ProcessLoadError::Invalid(_))), "{both:?}");
    }

    #[test]
    fn hold_buckets_to_the_configured_input_types() {
        // By default capital and factor slots may be buckets and spent
        // slots may not. The config can open a spent slot.
        let config = ProcessConfig::default();
        assert!(tooled().check_buckets(&config).is_ok());
        let factor = Process::new(2, "factor", 0)
            .with_input(ProcessInput::new(WOOD, 1.0, false, InputType::Factor, false).with_bucket(vec![WOOD, IRON]));
        assert!(factor.check_buckets(&config).is_ok());
        for kind in [InputType::Destroyed, InputType::Consumed] {
            let spent = Process::new(3, "spent", 0)
                .with_input(ProcessInput::new(WOOD, 1.0, false, kind.clone(), false).with_bucket(vec![WOOD, IRON]));
            assert!(matches!(spent.check_buckets(&config), Err(ProcessLoadError::Invalid(_))), "{kind:?}");
            let open = ProcessConfig { bucket_destroyed: true, bucket_consumed: true, ..ProcessConfig::default() };
            assert!(spent.check_buckets(&open).is_ok());
        }
        let closed = ProcessConfig { bucket_capital: false, ..ProcessConfig::default() };
        assert!(tooled().check_buckets(&closed).is_err());
        // A plain slot passes whatever the config says.
        let plain = Process::new(4, "plain", 0).with_input(ProcessInput::new(WOOD, 1.0, false, InputType::Destroyed, false));
        assert!(plain.check_buckets(&closed).is_ok());
        // World data with a spent bucket does not load under the defaults.
        let text = r#"
[[goods]]
id = 1
name = "wood"
mass = 1.0
volume = 1.0
[[goods]]
id = 2
name = "iron"
mass = 1.0
volume = 1.0
[[goods]]
id = 4
name = "made"
mass = 1.0
volume = 1.0

[[processes]]
id = 1
name = "spent"
inputs = [{ bucket = [1, 2], amount = 1.0 }]
outputs = [{ good = 4, amount = 1.0 }]
"#;
        let loaded = Factuals::load_from_toml(text);
        assert!(matches!(loaded, Err(FactualsLoadError::InvalidProcess(_))), "{:?}", loaded.err());
    }

    #[test]
    fn fold_other_members_claims_onto_the_current_good_once() {
        // Two lines share the tool bucket. Two reserved iron tools cover
        // the wood the buyer would seek, counted once, not once a line.
        let first = tooled();
        let mut second = tooled();
        second.id = 2;
        let mut claimed = [(IRON, 2.0), (BRONZE, 0.5)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        fold_bucket_claims([&first, &second], &mut claimed);
        near(claimed[&WOOD], 2.5);
        near(claimed[&IRON], 2.0);
        // A process with no bucket leaves the claims as they are.
        let plain = Process::new(3, "plain", 0).with_input(ProcessInput::new(WOOD, 1.0, false, InputType::Capital, false));
        let mut claimed = [(IRON, 2.0)].into_iter().collect::<crate::game::util::HashMap<_, _>>();
        fold_bucket_claims([&plain], &mut claimed);
        assert!(!claimed.contains_key(&WOOD));
    }

    #[test]
    fn list_an_optional_bucket_once_for_any_member() {
        let process = Process::new(1, "optional", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(tools(true));
        assert_eq!(process.listed_optionals(&[IRON]).len(), 1);
        assert_eq!(process.listed_optionals(&[WOOD, IRON, BRONZE]).len(), 1);
        assert!(process.listed_optionals(&[MADE]).is_empty());
        assert_eq!(crate::game::firm::optional_goods(&process), vec![WOOD, IRON, BRONZE]);
    }
}
