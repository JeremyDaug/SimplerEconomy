//! Tech desire changes: a tech, once a market holds it, edits the
//! demographic desires of every species and culture, then each pop's own
//! copy of them, see [`DesireChange`].

use crate::game::util::HashMap;

use crate::game::demographic_source::DemographicSource;
use crate::game::desire::{DemoDesire, DesireTarget};
use crate::game::factuals::Factuals;
use crate::game::pop::Pop;
use crate::game::tech::{DesireChange, DesireGood};

/// # Desire Edits
///
/// The demographic desires a run of [`Factuals::apply_desire_changes`]
/// added, changed or removed, each named by its source and id.
/// [`Pop::apply_desire_edits`] brings a pop's desires in line with them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DesireEdits {
    /// New demographic desires.
    pub added: Vec<(DemographicSource, usize)>,
    /// Demographic desires whose goods, amount or tier changed.
    pub changed: Vec<(DemographicSource, usize)>,
    /// Demographic desires removed.
    pub removed: Vec<(DemographicSource, usize)>,
}

impl DesireEdits {
    /// # Is Empty
    ///
    /// Whether no desire was added, changed or removed. Returns that check.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }

    /// # Mark Changed
    ///
    /// Records `key` as changed, once, unless it was added this run.
    fn mark_changed(&mut self, key: (DemographicSource, usize)) {
        if !self.added.contains(&key) && !self.changed.contains(&key) {
            self.changed.push(key);
        }
    }

    /// # Mark Removed
    ///
    /// Records `key` as removed, and drops it from added and changed.
    fn mark_removed(&mut self, key: (DemographicSource, usize)) {
        let was_added = self.added.contains(&key);
        self.added.retain(|other| *other != key);
        self.changed.retain(|other| *other != key);
        if !was_added {
            self.removed.push(key);
        }
    }
}

/// # Holds Good
///
/// Whether `desire`'s bucket holds `good`. Returns that check.
fn holds_good(desire: &DemoDesire, good: usize) -> bool {
    desire.bucket.iter().any(|target| target.good == good)
}

/// # Put Good
///
/// Puts `good` in `desire`'s bucket. A good already there keeps the larger
/// efficiency, so repeats never add up. Returns whether the bucket changed.
fn put_good(desire: &mut DemoDesire, good: &DesireGood) -> bool {
    match desire.bucket.iter_mut().find(|target| target.good == good.good) {
        Some(target) if good.efficiency > target.efficiency => {
            target.efficiency = good.efficiency;
            true
        }
        Some(_) => false,
        None => {
            desire.bucket.push(DesireTarget::new(good.good, good.kind.target_type(), good.efficiency));
            true
        }
    }
}

/// # Change Desires
///
/// Makes `change` to one demographic's `desires`, which come from
/// `source`. `adds` says whether an added desire goes to this
/// demographic. Desires go in id order. Each desire added, changed or
/// removed is recorded in `edits`.
fn change_desires(
    desires: &mut HashMap<usize, DemoDesire>,
    source: DemographicSource,
    change: &DesireChange,
    adds: bool,
    edits: &mut DesireEdits,
) {
    let mut ids: Vec<usize> = desires.keys().copied().collect();
    ids.sort_unstable();
    match change {
        DesireChange::AddDesire { goods, amount, tier, scalar, decay } => {
            if !adds {
                return;
            }
            // A desire that already holds one of the goods takes the rest.
            let held = ids.iter().copied().find(|id| goods.iter().any(|good| holds_good(&desires[id], good.good)));
            if let Some(id) = held {
                let desire = desires.get_mut(&id).expect("listed id");
                let mut changed = false;
                for good in goods {
                    changed |= put_good(desire, good);
                }
                if *amount > desire.amount {
                    desire.set_amount(*amount);
                    changed = true;
                }
                if changed {
                    edits.mark_changed((source, id));
                }
                return;
            }
            // Otherwise a new desire, last in its tier.
            let id = ids.last().map_or(1, |last| last + 1);
            let priority = desires
                .values()
                .filter(|desire| desire.tier == *tier)
                .map(|desire| desire.priority + 1)
                .max()
                .unwrap_or(0);
            let mut desire = DemoDesire::new(id)
                .with_tier(*tier)
                .with_priority(priority)
                .with_scalar(scalar.scaling())
                .with_decay(*decay)
                .with_amount(*amount);
            for good in goods {
                put_good(&mut desire, good);
            }
            desires.insert(id, desire);
            edits.added.push((source, id));
        }
        DesireChange::AddGood { to, good } => {
            for id in ids {
                let desire = desires.get_mut(&id).expect("listed id");
                if holds_good(desire, *to) && put_good(desire, good) {
                    edits.mark_changed((source, id));
                }
            }
        }
        DesireChange::RemoveGood { good } => {
            for id in ids {
                let desire = desires.get_mut(&id).expect("listed id");
                if !holds_good(desire, *good) {
                    continue;
                }
                desire.bucket.retain(|target| target.good != *good);
                // A desire with no good left goes too.
                if desire.bucket.is_empty() {
                    desires.remove(&id);
                    edits.mark_removed((source, id));
                } else {
                    edits.mark_changed((source, id));
                }
            }
        }
        DesireChange::RemoveDesire { with } => {
            for id in ids {
                if holds_good(&desires[&id], *with) {
                    desires.remove(&id);
                    edits.mark_removed((source, id));
                }
            }
        }
        DesireChange::LowerDesire { with } => {
            for id in ids {
                let desire = desires.get_mut(&id).expect("listed id");
                if desire.tier == 2 && holds_good(desire, *with) {
                    desire.tier = 1;
                    edits.mark_changed((source, id));
                }
            }
        }
    }
}

impl Factuals {
    /// # Apply Desire Changes
    ///
    /// Makes the [`crate::game::tech::Technology::desire_changes`] of tech
    /// `tech`, in list order, to the demographic desires of every species,
    /// then every culture, each in id order. An added desire goes to every
    /// culture, or to every species when no culture is loaded. An unknown
    /// tech changes nothing. Call it once per tech: the changes do not stack
    /// (see [`DesireChange`]), but merges are recorded as changes. Returns
    /// the [`DesireEdits`] for [`Pop::apply_desire_edits`].
    pub fn apply_desire_changes(&mut self, tech: usize) -> DesireEdits {
        let mut edits = DesireEdits::default();
        let Some(changes) = self.tech_tree.get_tech(tech).map(|tech| tech.desire_changes.clone()) else {
            return edits;
        };
        let species_add = self.cultures.is_empty();
        let mut species_ids: Vec<usize> = self.species.keys().copied().collect();
        species_ids.sort_unstable();
        let mut culture_ids: Vec<usize> = self.cultures.keys().copied().collect();
        culture_ids.sort_unstable();
        for change in &changes {
            // Species, then cultures, each in id order.
            for &id in &species_ids {
                let desires = &mut self.species.get_mut(&id).expect("listed id").desires;
                change_desires(desires, DemographicSource::Species(id), change, species_add, &mut edits);
            }
            for &id in &culture_ids {
                let desires = &mut self.cultures.get_mut(&id).expect("listed id").desires;
                change_desires(desires, DemographicSource::Culture(id), change, true, &mut edits);
            }
        }
        edits
    }
}

impl Pop {
    /// # Is From
    ///
    /// Whether `source` is this pop's species, culture, or religion. Returns
    /// that check.
    pub fn is_from(&self, source: DemographicSource) -> bool {
        match source {
            DemographicSource::Species(id) => self.demographics.species == id,
            DemographicSource::Culture(id) => self.demographics.culture == id,
            DemographicSource::Religion(id) => self.demographics.religion == id,
        }
    }

    /// # Apply Desire Edits
    ///
    /// Brings this pop's desires in line with `edits` from
    /// [`Factuals::apply_desire_changes`], read from `factuals`. A removed
    /// desire goes. A changed desire takes its demographic desire's goods
    /// and tier, keeping its satisfaction, and moves to the end of a new
    /// tier. An added desire from this pop's species or culture is
    /// created at the end of its tier. Amounts are then rescaled through
    /// [`Pop::apply_demographic_changes`].
    pub fn apply_desire_edits(&mut self, factuals: &Factuals, edits: &DesireEdits) {
        if edits.is_empty() {
            return;
        }
        // Removed desires go.
        for tier in self.desires.iter_mut() {
            tier.retain(|desire| !edits.removed.contains(&(desire.source, desire.demo_desire_id)));
        }
        // Changed desires take their goods and tier.
        let mut moved = Vec::new();
        for (tier_index, tier) in self.desires.iter_mut().enumerate() {
            let mut at = 0;
            while at < tier.len() {
                let desire = &mut tier[at];
                let key = (desire.source, desire.demo_desire_id);
                let demo = edits.changed.contains(&key).then(|| factuals.source_demo_desire(desire)).flatten();
                if let Some(demo) = demo {
                    desire.target = demo.bucket.clone();
                    desire.tier = demo.tier;
                    if demo.tier != tier_index {
                        moved.push(tier.remove(at));
                        continue;
                    }
                }
                at += 1;
            }
        }
        for desire in moved {
            let tier = desire.tier;
            self.desires[tier].push(desire);
        }
        // Added desires from this pop's species or culture.
        for &(source, id) in &edits.added {
            if !self.is_from(source) {
                continue;
            }
            let held = self.desires.iter().flatten().any(|desire| desire.source == source && desire.demo_desire_id == id);
            let demo = match source {
                DemographicSource::Species(at) => factuals.species.get(&at).and_then(|species| species.find_desire(id)),
                DemographicSource::Culture(at) => factuals.cultures.get(&at).and_then(|culture| culture.find_desire(id)),
                DemographicSource::Religion(at) => factuals.religions.get(&at).and_then(|religion| religion.find_desire(id)),
            };
            if let (false, Some(demo)) = (held, demo) {
                let desire = demo.create_desire(self, source);
                self.desires[demo.tier].push(desire);
            }
        }
        // Amounts follow the demographic desires.
        self.apply_demographic_changes(factuals);
    }
}

#[cfg(test)]
mod desire_change_should {
    use std::collections::BTreeMap;

    use super::*;
    use crate::game::culture::Culture;
    use crate::game::desire::DesireTargetType;
    use crate::game::household::Household;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::species::Species;
    use crate::game::tech::{DesireScale, DesireUse, Technology};

    const FOOD: usize = 3;
    const IRON_TOOLS: usize = 12;
    const POTS: usize = 27;
    const STEEL_TOOLS: usize = 102;
    const CUTLERY: usize = 104;
    const VILLAGE: DemographicSource = DemographicSource::Culture(1);

    fn demo(id: usize, tier: usize, good: usize) -> DemoDesire {
        DemoDesire::new(id)
            .with_tier(tier)
            .with_scalar(ScalingFactor::Household(1.0))
            .with_good(DesireTarget::new(good, DesireTargetType::Use, 1.0))
            .with_amount(1.0)
    }

    fn good(good: usize, efficiency: f64) -> DesireGood {
        DesireGood { good, efficiency, kind: DesireUse::Use }
    }

    fn add_desire(goods: Vec<DesireGood>, amount: f64) -> DesireChange {
        DesireChange::AddDesire { goods, amount, tier: 2, scalar: DesireScale::Household, decay: 1.0 }
    }

    /// Species 0 wants food (basic). Culture 1 wants tools and storage
    /// (luxury). Techs 1 to 4 make `changes` in order.
    fn world(changes: Vec<Vec<DesireChange>>) -> Factuals {
        let mut factuals = Factuals::new()
            .with_species(Species::new(0, "human").with_desire(demo(1, 0, FOOD)))
            .with_culture(Culture::new(1, "village").with_desire(demo(1, 2, IRON_TOOLS)).with_desire(demo(2, 2, POTS)));
        let mut techs = BTreeMap::new();
        for (at, list) in changes.into_iter().enumerate() {
            let id = at + 1;
            let mut tech = Technology::new(id, format!("tech {id}"), 10.0, &["any"]);
            tech.desire_changes = list;
            techs.insert(id, tech);
        }
        factuals.tech_tree.insert_techs(techs).unwrap();
        factuals
    }

    /// A pop of 10 households of species 0 and culture 1, with their desires.
    fn pop(factuals: &Factuals) -> Pop {
        let mut pop = Pop::new(1);
        pop.demographics.species = 0;
        pop.demographics.culture = 1;
        pop.demographics.household = Household::with_count(10.0);
        let mut made = Vec::new();
        for (source, desires) in [
            (DemographicSource::Species(0), &factuals.species[&0].desires),
            (VILLAGE, &factuals.cultures[&1].desires),
        ] {
            let mut ids: Vec<&usize> = desires.keys().collect();
            ids.sort();
            for id in ids {
                made.push(desires[id].create_desire(&pop, source));
            }
        }
        for desire in made {
            let tier = desire.tier;
            pop.desires[tier].push(desire);
        }
        pop
    }

    /// Applies tech `tech` to `factuals` and `pop`.
    fn apply(factuals: &mut Factuals, pop: &mut Pop, tech: usize) -> DesireEdits {
        let edits = factuals.apply_desire_changes(tech);
        pop.apply_desire_edits(factuals, &edits);
        edits
    }

    /// The goods and efficiencies of the pop's desires in `tier`.
    fn tier_goods(pop: &Pop, tier: usize) -> Vec<Vec<(usize, f64)>> {
        pop.desires[tier].iter().map(|desire| desire.target.iter().map(|t| (t.good, t.efficiency)).collect()).collect()
    }

    #[test]
    fn add_a_luxury_desire_to_every_culture_and_its_pops() {
        let mut factuals = world(vec![vec![add_desire(vec![good(CUTLERY, 1.0)], 2.0)]]);
        let mut pop = pop(&factuals);
        let edits = apply(&mut factuals, &mut pop, 1);
        assert_eq!(edits.added, vec![(VILLAGE, 3)]);
        let added = factuals.cultures[&1].find_desire(3).unwrap();
        assert_eq!((added.tier, added.amount), (2, 2.0));
        // The species holds no added desire while a culture is loaded.
        assert_eq!(factuals.species[&0].desires.len(), 1);
        // The pop takes it last in luxury, at 2 per household.
        assert_eq!(tier_goods(&pop, 2), vec![vec![(IRON_TOOLS, 1.0)], vec![(POTS, 1.0)], vec![(CUTLERY, 1.0)]]);
        assert_eq!(pop.desires[2][2].amount, 20.0);
    }

    #[test]
    fn merge_an_added_desire_into_one_that_already_holds_its_good() {
        let first = add_desire(vec![good(CUTLERY, 2.0)], 3.0);
        let second = add_desire(vec![good(CUTLERY, 1.0), good(POTS, 1.0)], 1.0);
        let mut factuals = world(vec![vec![first], vec![second]]);
        let mut pop = pop(&factuals);
        apply(&mut factuals, &mut pop, 1);
        let edits = apply(&mut factuals, &mut pop, 2);
        // Storage holds pots, so the second desire merges into it: no new desire.
        assert!(edits.added.is_empty());
        assert_eq!(factuals.cultures[&1].desires.len(), 3);
        let storage = factuals.cultures[&1].find_desire(2).unwrap();
        assert_eq!(storage.bucket.iter().map(|t| (t.good, t.efficiency)).collect::<Vec<_>>(), vec![(POTS, 1.0), (CUTLERY, 1.0)]);
        assert_eq!(storage.amount, 1.0);
        // The cutlery desire keeps its own larger efficiency and amount.
        let cutlery = factuals.cultures[&1].find_desire(3).unwrap();
        assert_eq!((cutlery.bucket[0].efficiency, cutlery.amount), (2.0, 3.0));
        assert_eq!(pop.desires[2][1].target.len(), 2);
    }

    #[test]
    fn keep_the_largest_efficiency_when_techs_add_the_same_good() {
        let add = |efficiency| DesireChange::AddGood { to: IRON_TOOLS, good: good(STEEL_TOOLS, efficiency) };
        let mut factuals = world(vec![vec![add(2.0)], vec![add(1.0)], vec![add(3.0)]]);
        let mut pop = pop(&factuals);
        apply(&mut factuals, &mut pop, 1);
        assert_eq!(tier_goods(&pop, 2)[0], vec![(IRON_TOOLS, 1.0), (STEEL_TOOLS, 2.0)]);
        // 2 then 1 stays 2, and changes nothing.
        assert!(apply(&mut factuals, &mut pop, 2).is_empty());
        assert_eq!(tier_goods(&pop, 2)[0], vec![(IRON_TOOLS, 1.0), (STEEL_TOOLS, 2.0)]);
        // A larger value replaces it, never a sum.
        apply(&mut factuals, &mut pop, 3);
        assert_eq!(tier_goods(&pop, 2)[0], vec![(IRON_TOOLS, 1.0), (STEEL_TOOLS, 3.0)]);
    }

    #[test]
    fn remove_a_good_once_when_two_techs_remove_it() {
        let add = DesireChange::AddGood { to: IRON_TOOLS, good: good(STEEL_TOOLS, 1.0) };
        let remove = DesireChange::RemoveGood { good: IRON_TOOLS };
        let mut factuals = world(vec![vec![add, remove.clone()], vec![remove]]);
        let mut pop = pop(&factuals);
        pop.desires[2][0].satisfaction = 5.0;
        let edits = apply(&mut factuals, &mut pop, 1);
        assert_eq!(edits.changed, vec![(VILLAGE, 1)]);
        assert_eq!(tier_goods(&pop, 2), vec![vec![(STEEL_TOOLS, 1.0)], vec![(POTS, 1.0)]]);
        assert_eq!(pop.desires[2][0].satisfaction, 5.0);
        // The second removal finds nothing to remove.
        assert!(apply(&mut factuals, &mut pop, 2).is_empty());
        assert_eq!(tier_goods(&pop, 2), vec![vec![(STEEL_TOOLS, 1.0)], vec![(POTS, 1.0)]]);
    }

    #[test]
    fn remove_a_desire_left_with_no_good_or_named_by_a_good() {
        let mut factuals = world(vec![
            vec![DesireChange::RemoveGood { good: IRON_TOOLS }],
            vec![DesireChange::RemoveDesire { with: POTS }],
            vec![DesireChange::RemoveDesire { with: POTS }],
        ]);
        let mut pop = pop(&factuals);
        assert_eq!(apply(&mut factuals, &mut pop, 1).removed, vec![(VILLAGE, 1)]);
        assert_eq!(apply(&mut factuals, &mut pop, 2).removed, vec![(VILLAGE, 2)]);
        assert!(apply(&mut factuals, &mut pop, 3).is_empty());
        assert!(factuals.cultures[&1].desires.is_empty());
        assert!(pop.desires[2].is_empty());
        // The species' basic desire is untouched.
        assert_eq!(tier_goods(&pop, 0), vec![vec![(FOOD, 1.0)]]);
    }

    #[test]
    fn lower_a_luxury_desire_to_common_and_move_the_pops_copy() {
        let mut factuals = world(vec![vec![
            add_desire(vec![good(CUTLERY, 1.0)], 1.0),
            DesireChange::LowerDesire { with: CUTLERY },
            DesireChange::LowerDesire { with: FOOD },
        ]]);
        let mut pop = pop(&factuals);
        let edits = apply(&mut factuals, &mut pop, 1);
        // Added and lowered the same day: one addition, already common.
        assert_eq!(edits.added, vec![(VILLAGE, 3)]);
        assert!(edits.changed.is_empty());
        assert_eq!(factuals.cultures[&1].find_desire(3).unwrap().tier, 1);
        assert_eq!(tier_goods(&pop, 1), vec![vec![(CUTLERY, 1.0)]]);
        assert_eq!(pop.desires[1][0].tier, 1);
        assert_eq!(pop.desires[2].len(), 2);
        // A basic desire is not luxury, so it stays.
        assert_eq!(tier_goods(&pop, 0), vec![vec![(FOOD, 1.0)]]);
    }

    #[test]
    fn move_a_held_luxury_desire_to_common_keeping_its_satisfaction() {
        let mut factuals = world(vec![vec![DesireChange::LowerDesire { with: POTS }]]);
        let mut pop = pop(&factuals);
        pop.desires[2][1].satisfaction = 4.0;
        let edits = apply(&mut factuals, &mut pop, 1);
        assert_eq!(edits.changed, vec![(VILLAGE, 2)]);
        assert_eq!(tier_goods(&pop, 1), vec![vec![(POTS, 1.0)]]);
        assert_eq!((pop.desires[1][0].tier, pop.desires[1][0].satisfaction), (1, 4.0));
        assert_eq!(tier_goods(&pop, 2), vec![vec![(IRON_TOOLS, 1.0)]]);
    }

    #[test]
    fn add_to_species_when_no_culture_is_loaded() {
        let mut factuals = world(vec![vec![add_desire(vec![good(CUTLERY, 1.0)], 1.0)]]);
        factuals.cultures.clear();
        let edits = factuals.apply_desire_changes(1);
        assert_eq!(edits.added, vec![(DemographicSource::Species(0), 2)]);
        assert_eq!(factuals.species[&0].find_desire(2).unwrap().tier, 2);
    }

    #[test]
    fn keep_pop_desire_amounts_synced_after_a_merge() {
        let mut factuals = world(vec![vec![add_desire(vec![good(POTS, 1.0)], 3.0)]]);
        let mut pop = pop(&factuals);
        apply(&mut factuals, &mut pop, 1);
        // Storage merges and takes the larger amount, 3 per household.
        assert_eq!(pop.desires[2][1].amount, 30.0);
        // The daily sync leaves it there.
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[2][1].amount, 30.0);
    }
}
