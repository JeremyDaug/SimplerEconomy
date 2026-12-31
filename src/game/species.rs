#![allow(dead_code)]

use crate::game::util::HashMap;

use crate::game::{
    desire::DemoDesire,
    effects::DemographicEffect,
    household::{BirthSentiment, DemographicRates},
};

/// # Species
///
/// The species of a pop. Defines the basic needs required for life, and may later
/// include environment-dependent needs and demographic rate modifiers.
///
/// By default this is human; additional species types may be added later.
#[derive(Debug, Clone)]
pub struct Species {
    /// The unique ID of the species.
    pub id: usize,
    /// The name of the species.
    pub name: String,
    /// The ID of the nation this is connected to. If a species is not connected to any
    /// nation, it is set to 0.
    pub nation: usize,
    /// Demographic desires keyed by `DemoDesire.id` for O(1) lookup.
    ///
    /// Tier lives on each `DemoDesire`; amounts are scaled for 1 household.
    pub desires: HashMap<usize, DemoDesire>,
    /// The Universal Effects on people with this species.
    ///
    /// This is for effects that are not contingent on other factors like desires.
    /// For example, Flat Birth/Moratlity Effects, Research or Culture bonuses,
    /// labor Efficiency changes, and so on.
    pub species_effects: Vec<DemographicEffect>,
    /// A species Demographic Rates, which act as a default rate for a population in
    /// general.
    ///
    /// Currently, the baseline is set by `DemographicRates::baseline()`
    pub species_demo_eff: DemographicRates,
    /// Birth change at a full share of one emotion.
    ///
    /// Defaults to [`BirthSentiment::human`]. Culture, stratum, and religion
    /// add theirs.
    pub birth_sentiment: BirthSentiment,
    /// Share of on-hand Time this species may commit to wage work. `0..=1`.
    ///
    /// Culture, stratum, and religion add their own fractions on top. The sum is clamped
    /// in [`crate::game::factuals::Factuals::work_time_fraction`].
    pub work_time_fraction: f64,
    /// Goods this species keeps consuming after its desires are done.
    ///
    /// Read through [`Self::sinks`]. Empty means the species has no such rule.
    sinks: Vec<SpeciesSink>,
    /// When true, pops should refresh effective demographic rates this turn.
    ///
    /// TODO: Smoother multi-turn application of large rate swings if needed.
    pub household_changed: bool,
}

impl Species {
    /// # New
    ///
    /// Creates a species with the given id and name.
    /// Nation starts at 0. Desires start empty.
    pub fn new(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            nation: 0,
            desires: HashMap::default(),
            species_effects: vec![],
            species_demo_eff: DemographicRates::zero(),
            birth_sentiment: BirthSentiment::human(),
            work_time_fraction: 0.5,
            household_changed: false,
            sinks: Vec::new(),
        }
    }

    /// # With Id
    ///
    /// Sets the species' unique ID.
    pub fn with_id(mut self, id: usize) -> Self {
        self.id = id;
        self
    }

    /// # With Name
    ///
    /// Sets the species' display name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// # With Nation
    ///
    /// Sets the connected nation id. `0` means none.
    pub fn with_nation(mut self, nation: usize) -> Self {
        self.nation = nation;
        self
    }

    /// # With Desire
    ///
    /// Adds a demographic desire keyed by its id.
    /// Debug-asserts that the desire's tier is 0, 1, or 2.
    /// Panics if a desire with the same id already exists.
    pub fn with_desire(mut self, desire: DemoDesire) -> Self {
        debug_assert!(desire.tier <= 2, "Desire tier must be 0, 1, or 2.");
        let id = desire.id;
        if self.desires.insert(id, desire).is_some() {
            panic!("DemoDesire {id} already exists on species {}.", self.id);
        }
        self
    }

    /// # Find Desire
    ///
    /// Finds a demo desire by id.
    pub fn find_desire(&self, desire_id: usize) -> Option<&DemoDesire> {
        self.desires.get(&desire_id)
    }

    /// # With Sink
    ///
    /// Adds one bottomless good this species accepts after its desires.
    ///
    /// `good` is that good. `efficiency` is the living one household gains
    /// from one unit, and it must be finite and above 0. Panics if this
    /// species already sinks `good`. Returns the species.
    pub fn with_sink(mut self, good: usize, efficiency: f64) -> Self {
        debug_assert!(
            efficiency.is_finite() && efficiency > 0.0,
            "sink efficiency must be finite and > 0"
        );
        if self.sinks.iter().any(|sink| sink.good == good) {
            panic!("Species {} already sinks good {good}.", self.id);
        }
        self.sinks.push(SpeciesSink { good, efficiency });
        self
    }

    /// # Sinks
    ///
    /// The bottomless goods on this species, in the order they were added.
    pub fn sinks(&self) -> &[SpeciesSink] {
        &self.sinks
    }
}

/// # Species Sink
///
/// One good a species keeps consuming after its desires are finished.
///
/// `efficiency` is the living one household gains from consuming one unit.
#[derive(Debug, Clone)]
pub struct SpeciesSink {
    /// Good id this species accepts without a desire.
    pub good: usize,
    /// Living added per unit consumed by one household.
    pub efficiency: f64,
}
