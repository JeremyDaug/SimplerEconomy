use std::collections::{BTreeMap, BTreeSet};
use crate::game::util::HashMap;

use rand::RngCore;

use crate::game::good::Good;
use crate::game::process::Process;
use crate::game::tech::{TechLoadError, Technology};

/// # Tech Tree
///
/// Every [`Technology`] in the world, keyed by id, and which goods each
/// locks.
///
/// A process is locked behind its
/// [`crate::game::process::Process::tech_source`], and a good behind the
/// tech that lists it in [`Technology::goods`]. A locked process or good is
/// open to a holder that knows its tech, see [`Self::is_known`]. Tech is
/// held in two places: the market's [`TechState`], which everyone in that
/// market uses, and each firm's own [`TechState`] on top of it. Pops hold
/// none.
///
/// Techs are learned by experience, see [`Self::learn`], and by the
/// research a firm buys, see [`Self::research`], and a tech a firm knows
/// spreads to its market over time, see [`Self::spread_day`].
#[derive(Debug, Clone, Default)]
pub struct TechTree {
    /// Every tech, keyed by id.
    pub techs: BTreeMap<usize, Technology>,
    /// Good -> the tech that locks it. Built by [`Self::link`].
    good_tech: HashMap<usize, usize>,
}

/// # Tech State
///
/// What one holder knows: the techs it unlocked and the experience it has
/// gathered toward the rest. The market holds one, see
/// [`crate::game::market::Market::tech`], and so does each firm, see
/// [`crate::game::firm::Firm::tech`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TechState {
    /// Techs this holder unlocked.
    pub unlocked: BTreeSet<usize>,
    /// Experience gathered toward techs not yet unlocked.
    pub experience: BTreeMap<usize, f64>,
}

impl TechState {
    /// # Knows
    ///
    /// Whether this holder unlocked `tech`. A start tech is not stored
    /// here, see [`TechTree::is_known`]. Returns that check.
    pub fn knows(&self, tech: usize) -> bool {
        self.unlocked.contains(&tech)
    }

    /// # Experience Toward
    ///
    /// Experience gathered toward `tech`, 0 when none. Returns that amount.
    pub fn experience_toward(&self, tech: usize) -> f64 {
        self.experience.get(&tech).copied().unwrap_or(0.0)
    }
}

/// One tech reaching a holder, kept on
/// [`crate::game::market::Market::tech_unlocks`].
#[derive(Debug, Clone, PartialEq)]
pub struct TechUnlock {
    /// Turn it was unlocked.
    pub turn: u64,
    /// The tech.
    pub tech: usize,
    /// The firm that unlocked it, or None for the market.
    pub firm: Option<usize>,
    /// Whether the market got it by spread from firms rather than from
    /// pop experience.
    pub by_spread: bool,
}

impl TechTree {
    /// # New
    ///
    /// An empty tree. Nothing is locked. Returns it.
    pub fn new() -> Self {
        Self::default()
    }

    /// # Get Techs
    ///
    /// Returns every technology in this tree, keyed by id.
    pub fn get_techs(&self) -> &BTreeMap<usize, Technology> {
        &self.techs
    }

    /// # Is Empty
    ///
    /// Whether the tree has no techs. Returns that check.
    pub fn is_empty(&self) -> bool {
        self.techs.is_empty()
    }

    /// # Get Tech
    ///
    /// The tech with this id, if there is one. Returns it.
    pub fn get_tech(&self, id: usize) -> Option<&Technology> {
        self.techs.get(&id)
    }

    /// # Good Tech
    ///
    /// The tech that locks `good`, if any. Returns its id.
    pub fn good_tech(&self, good: usize) -> Option<usize> {
        self.good_tech.get(&good).copied()
    }

    /// # Insert Techs
    ///
    /// Adds `techs` to the tree. A tech id already in the tree is
    /// [`TechLoadError::Duplicate`] and nothing is added. Call
    /// [`Self::link`] after. Returns the first error.
    pub fn insert_techs(&mut self, techs: BTreeMap<usize, Technology>) -> Result<(), TechLoadError> {
        if let Some(&id) = techs.keys().find(|id| self.techs.contains_key(id)) {
            return Err(TechLoadError::Duplicate(id));
        }
        self.techs.extend(techs);
        Ok(())
    }

    /// # Link
    ///
    /// Checks the tree against `goods` and `processes`, and builds the
    /// parts of each tech that come from the rest of the world.
    ///
    /// Each parent must be another tech in the tree, and the parents may
    /// not loop. [`Technology::children`] and [`Technology::tier`] are
    /// built from the parents. A process a tech lists takes that tech as
    /// its [`Process::tech_source`]. A process already locked behind
    /// another tech is an error. Once the tree has a tech, a process whose
    /// `tech_source` names no tech is an error.
    /// [`Technology::processes`] is then every process locked behind it, in
    /// id order.
    ///
    /// Each good a tech lists must be loaded, at most one tech may list a
    /// good, and one of that tech's processes must put the good out. A
    /// process open from the start, with no tech or a start tech, may not
    /// put out a locked good or take one as a single-good input. A bucket
    /// slot may list a locked good: buyers skip it until it opens, see
    /// [`crate::game::factuals::Factuals::pick_bucket_goods`].
    ///
    /// Each good a tech's desire change names must be loaded.
    ///
    /// Safe to call again after more processes load. Returns the first
    /// error.
    pub fn link(
        &mut self,
        goods: &HashMap<usize, Good>,
        processes: &mut HashMap<usize, Process>,
    ) -> Result<(), TechLoadError> {
        let ids: Vec<usize> = self.techs.keys().copied().collect();
        // Parents exist and are other techs.
        for tech in self.techs.values() {
            for &parent in &tech.parents {
                if parent == tech.id || !self.techs.contains_key(&parent) {
                    return Err(TechLoadError::Invalid(format!("tech {} has a parent {parent} that is not another tech", tech.id)));
                }
            }
        }
        // Children from parents.
        let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for tech in self.techs.values() {
            for &parent in &tech.parents {
                children.entry(parent).or_default().push(tech.id);
            }
        }
        // Tiers, which also finds a loop.
        let mut tiers: HashMap<usize, usize> = HashMap::default();
        for &id in &ids {
            self.tier_of(id, &mut tiers, &mut Vec::new())?;
        }
        for (&id, tech) in self.techs.iter_mut() {
            tech.children = children.remove(&id).unwrap_or_default();
            tech.tier = tiers[&id];
        }
        // Goods a desire change names are loaded.
        for tech in self.techs.values() {
            for change in &tech.desire_changes {
                if let Some(good) = change.goods().into_iter().find(|good| !goods.contains_key(good)) {
                    return Err(TechLoadError::Invalid(format!("tech {} desire change names good {good}, which is not loaded", tech.id)));
                }
            }
        }
        // Processes a tech lists take it as their source.
        for tech in self.techs.values() {
            for &id in &tech.processes {
                let Some(process) = processes.get_mut(&id) else {
                    return Err(TechLoadError::Invalid(format!("tech {} unlocks process {id}, which is not loaded", tech.id)));
                };
                if process.tech_source != 0 && process.tech_source != tech.id {
                    return Err(TechLoadError::Invalid(format!(
                        "process {id} is locked behind both tech {} and tech {}",
                        process.tech_source, tech.id
                    )));
                }
                process.tech_source = tech.id;
            }
        }
        if self.is_empty() {
            self.good_tech.clear();
            return Ok(());
        }
        let mut process_ids: Vec<usize> = processes.keys().copied().collect();
        process_ids.sort_unstable();
        let mut locked: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &id in &process_ids {
            let source = processes[&id].tech_source;
            if source == 0 {
                continue;
            }
            if !self.techs.contains_key(&source) {
                return Err(TechLoadError::Invalid(format!("process {id} is locked behind tech {source}, which is not loaded")));
            }
            locked.entry(source).or_default().push(id);
        }
        for (&id, tech) in self.techs.iter_mut() {
            tech.processes = locked.remove(&id).unwrap_or_default();
        }
        // Goods: loaded, one tech each, and made by one of its processes.
        let mut good_tech = HashMap::default();
        for tech in self.techs.values() {
            for &good in &tech.goods {
                if !goods.contains_key(&good) {
                    return Err(TechLoadError::Invalid(format!("tech {} unlocks good {good}, which is not loaded", tech.id)));
                }
                if let Some(other) = good_tech.insert(good, tech.id) {
                    return Err(TechLoadError::Invalid(format!("good {good} is locked behind both tech {other} and tech {}", tech.id)));
                }
                let made = tech
                    .processes
                    .iter()
                    .any(|id| processes[id].outputs.iter().any(|output| output.good == good));
                if !made {
                    return Err(TechLoadError::Invalid(format!(
                        "tech {} unlocks good {good} but none of its processes make it",
                        tech.id
                    )));
                }
            }
        }
        self.good_tech = good_tech;
        // An open process may not need or make a locked good.
        let is_locked_good = |good: usize| {
            self.good_tech.get(&good).is_some_and(|tech| !self.techs[tech].start)
        };
        for &id in &process_ids {
            let process = &processes[&id];
            let open = process.tech_source == 0 || self.techs[&process.tech_source].start;
            if !open {
                continue;
            }
            if let Some(output) = process.outputs.iter().find(|output| is_locked_good(output.good)) {
                return Err(TechLoadError::Invalid(format!(
                    "process {id} is open from the start but makes good {}, which is locked",
                    output.good
                )));
            }
            if let Some(input) = process.inputs.iter().find(|input| !input.is_bucket() && is_locked_good(input.good)) {
                return Err(TechLoadError::Invalid(format!(
                    "process {id} is open from the start but takes good {}, which is locked",
                    input.good
                )));
            }
        }
        Ok(())
    }

    /// # Tier Of
    ///
    /// The tier of tech `id`: 0 with no parents, else one more than its
    /// highest parent. `tiers` keeps the tiers found so far, and `path`
    /// the techs being walked, so a parent already on it is a loop.
    /// Returns the tier, or an error on a loop.
    fn tier_of(&self, id: usize, tiers: &mut HashMap<usize, usize>, path: &mut Vec<usize>) -> Result<usize, TechLoadError> {
        if let Some(&tier) = tiers.get(&id) {
            return Ok(tier);
        }
        if path.contains(&id) {
            return Err(TechLoadError::Invalid(format!("tech {id} is its own ancestor")));
        }
        path.push(id);
        let mut tier = 0;
        for &parent in &self.techs[&id].parents {
            tier = tier.max(self.tier_of(parent, tiers, path)? + 1);
        }
        path.pop();
        tiers.insert(id, tier);
        Ok(tier)
    }

    /// # Is Known
    ///
    /// Whether any of `holders` knows `tech`. A start tech is known to
    /// all, and so is an id that is not in the tree, so it locks nothing.
    /// Returns that check.
    pub fn is_known(&self, tech: usize, holders: &[&TechState]) -> bool {
        match self.techs.get(&tech) {
            None => true,
            Some(row) => row.start || holders.iter().any(|holder| holder.knows(tech)),
        }
    }

    /// # Is Process Open
    ///
    /// Whether `holders` may run, found, or add a line of `process`: it
    /// has no [`Process::tech_source`] or one of them knows it. A firm
    /// passes its own state and its market's. Returns that check.
    pub fn is_process_open(&self, process: &Process, holders: &[&TechState]) -> bool {
        process.tech_source == 0 || self.is_known(process.tech_source, holders)
    }

    /// # Is Good Open
    ///
    /// Whether `good` is open to `holders`: no tech locks it, or one of
    /// them knows that tech. Returns that check.
    pub fn is_good_open(&self, good: usize, holders: &[&TechState]) -> bool {
        self.good_tech.get(&good).is_none_or(|&tech| self.is_known(tech, holders))
    }

    /// # Is Feature Open
    ///
    /// Whether `feature` is open to `holders`.
    ///
    /// A feature listed on no tech is open to all. A feature listed on a
    /// start tech is open to all. Otherwise it is open when one of
    /// `holders` knows a tech that lists it. Returns that check.
    ///
    /// Access rules: use [`crate::game::market::Market::feature_holders`]
    /// to build the list. A firm that discovers a tech has it immediately
    /// (its own state is included). Once the market knows, everyone has it
    /// (the market state is always included). A nation includes the tech of
    /// firms it owns; an institution includes the tech of firms it owns.
    /// Knowledge does not flow down unless granted. Institutions do not
    /// hold their own tech state today (their research goes to the market),
    /// so a government counting as having its institutions' tech is covered
    /// by the market inclusion until institutions get their own state.
    pub fn is_feature_open(&self, feature: &str, holders: &[&TechState]) -> bool {
        let locking: Vec<&Technology> = self
            .techs
            .values()
            .filter(|tech| tech.features.iter().any(|f| f == feature))
            .collect();
        if locking.is_empty() {
            return true;
        }
        locking.iter().any(|tech| tech.start || self.is_known(tech.id, holders))
    }

    /// # Feature Unlock Tech
    ///
    /// The lowest-id non-start technology that unlocks `feature`, if any.
    ///
    /// Used by UI screens to explain which technology unlocks a locked
    /// feature. Returns `None` when the feature is open from the start or
    /// unlisted.
    pub fn feature_unlock_tech(&self, feature: &str) -> Option<&Technology> {
        self.techs
            .values()
            .filter(|tech| !tech.start && tech.features.iter().any(|f| f == feature))
            .min_by_key(|tech| tech.id)
    }


    /// # Category Yield Bonus
    ///
    /// Multiplier for process output from known `bonus:<category>_yield:+N`
    /// features. `N` is a percent. Returns 1.0 when nothing matches.
    /// A process with several categories takes the highest matching bonus.
    pub fn category_yield_bonus(&self, categories: &[String], holders: &[&TechState]) -> f64 {
        let mut best = 0.0;
        for tech in self.techs.values().filter(|tech| tech.start || self.is_known(tech.id, holders)) {
            for feature in &tech.features {
                if let Some(rest) = feature.strip_prefix("bonus:") {
                    if let Some((cat_kind, n)) = rest.split_once(":+") {
                        if let Some(cat) = cat_kind.strip_suffix("_yield") {
                            if categories.iter().any(|c| c == cat) {
                                if let Ok(v) = n.parse::<f64>() {
                                    if v.is_finite() && v > best {
                                        best = v;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        1.0 + best / 100.0
    }

    /// # Share Cap
    ///
    /// The share count cap for `holders`.
    ///
    /// Starts at [`crate::game::good::SHARES_PER_FIRM`]. Every known (or
    /// start) feature of the form `share_cap:+N` adds `N`. Every known
    /// feature of the form `share_cap:*N` (or `share_cap:xN`) multiplies
    /// the running total by `N`. Additions apply first, then multiplies.
    /// A malformed value is ignored. Returns the final cap.
    pub fn share_cap(&self, holders: &[&TechState]) -> f64 {
        let mut add = 0.0;
        let mut mult = 1.0;
        for tech in self.techs.values().filter(|tech| tech.start || self.is_known(tech.id, holders)) {
            for feature in &tech.features {
                if let Some(n) = feature.strip_prefix("share_cap:+") {
                    if let Ok(v) = n.parse::<f64>() {
                        if v.is_finite() && v >= 0.0 {
                            add += v;
                        }
                    }
                } else if let Some(n) = feature.strip_prefix("share_cap:*").or_else(|| feature.strip_prefix("share_cap:x")) {
                    if let Ok(v) = n.parse::<f64>() {
                        if v.is_finite() && v > 0.0 {
                            mult *= v;
                        }
                    }
                }
            }
        }
        (crate::game::good::SHARES_PER_FIRM + add) * mult
    }


    /// # Category Yield Bonus
    ///
    /// Multiplier for process output from known `bonus:<category>_yield:+N`
    /// features. `N` is a percent. Returns 1.0 when nothing matches.
    /// A process with several categories takes the highest matching bonus.
        /// # Share Cap Boost
    ///
    /// Additive part of the share cap from known `share_cap:+N` features.
    ///
    /// See [`Self::share_cap`] for the full additive-then-multiplicative
    /// calculation. Returns the sum of the `N`s.
    pub fn share_cap_boost(&self, holders: &[&TechState]) -> f64 {
        self.techs
            .values()
            .filter(|tech| tech.start || self.is_known(tech.id, holders))
            .flat_map(|tech| tech.features.iter())
            .filter_map(|feature| feature.strip_prefix("share_cap:+").and_then(|n| n.parse::<f64>().ok()))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .sum()
    }

    /// # Learn Speed
    ///
    /// Share of each unit of experience that counts toward `tech` for
    /// `holders`: 1 with no parents, else the parents they know over all
    /// its parents. Returns that share, 0 for a tech not in the tree.
    pub fn learn_speed(&self, tech: usize, holders: &[&TechState]) -> f64 {
        let Some(row) = self.techs.get(&tech) else {
            return 0.0;
        };
        if row.parents.is_empty() {
            return 1.0;
        }
        let known = row.parents.iter().filter(|&&parent| self.is_known(parent, holders)).count();
        known as f64 / row.parents.len() as f64
    }

    /// # Targets
    ///
    /// The techs a run of `process` teaches `holders`, in id order, each
    /// with its [`Self::learn_speed`].
    ///
    /// A target is a tech none of `holders` knows, that shares a category
    /// with the process, see [`Technology::shares_category`], and that has
    /// no parents or at least one known parent. Returns those targets.
    pub fn targets(&self, process: &Process, holders: &[&TechState]) -> Vec<(usize, f64)> {
        if process.categories.is_empty() {
            return Vec::new();
        }
        self.techs
            .values()
            .filter(|tech| !self.is_known(tech.id, holders) && tech.shares_category(&process.categories))
            .map(|tech| (tech.id, self.learn_speed(tech.id, holders)))
            .filter(|&(_, speed)| speed > 0.0)
            .collect()
    }

    /// # Learn
    ///
    /// Gives `learner` the experience of `runs` completed runs of
    /// `process`, and unlocks what it pays for.
    ///
    /// `shared` is tech the learner also uses, the market's for a firm and
    /// None for the market itself. Each run is worth 1 experience. The
    /// learner cannot pick where it goes: the targets, see
    /// [`Self::targets`] over the learner and `shared`, each draw a weight
    /// from `rng` in id order, and the runs are split by those weights.
    /// Each target keeps its share times its [`Self::learn_speed`], so a
    /// tech missing parents learns slower. A target whose experience
    /// reaches its [`Technology::cost`] is unlocked for the learner and its
    /// experience is cleared.
    ///
    /// Returns the techs unlocked, in id order.
    pub fn learn(
        &self,
        learner: &mut TechState,
        shared: Option<&TechState>,
        process: &Process,
        runs: f64,
        rng: &mut dyn RngCore,
    ) -> Vec<usize> {
        if !(runs.is_finite() && runs > 0.0) {
            return Vec::new();
        }
        let targets = {
            let mut holders: Vec<&TechState> = vec![&*learner];
            holders.extend(shared);
            self.targets(process, &holders)
        };
        if targets.is_empty() {
            return Vec::new();
        }
        let weights: Vec<f64> = targets.iter().map(|_| unit_draw(rng)).collect();
        let total: f64 = weights.iter().sum();
        let mut unlocked = Vec::new();
        for (&(tech, speed), &weight) in targets.iter().zip(&weights) {
            let share = if total > 0.0 { weight / total } else { 1.0 / targets.len() as f64 };
            let gathered = learner.experience.entry(tech).or_insert(0.0);
            *gathered += runs * share * speed;
            if *gathered >= self.techs[&tech].cost {
                learner.experience.remove(&tech);
                learner.unlocked.insert(tech);
                unlocked.push(tech);
            }
        }
        unlocked
    }

    /// # Learn Unfocused
    ///
    /// Gives `learner` `amount` experience that is not tied to any
    /// process or category, such as a church's research, and unlocks what
    /// it pays for.
    ///
    /// The targets are every tech `learner` does not know whose
    /// [`Self::learn_speed`] is above 0, across categories, in id order.
    /// Each target draws a weight from `rng` in id order, and the amount
    /// is split by those weights, as [`Self::learn`] splits runs. Each
    /// target keeps its share times its learn speed. A target whose
    /// experience reaches its [`Technology::cost`] is unlocked for the
    /// learner and its experience is cleared. With no target, nothing is
    /// added and no draw is made.
    ///
    /// Returns the techs unlocked, in id order.
    pub fn learn_unfocused(&self, learner: &mut TechState, amount: f64, rng: &mut dyn RngCore) -> Vec<usize> {
        if !(amount.is_finite() && amount > 0.0) {
            return Vec::new();
        }
        let targets: Vec<(usize, f64)> = self
            .techs
            .values()
            .filter(|tech| !self.is_known(tech.id, &[learner]))
            .map(|tech| (tech.id, self.learn_speed(tech.id, &[learner])))
            .filter(|&(_, speed)| speed > 0.0)
            .collect();
        if targets.is_empty() {
            return Vec::new();
        }
        let weights: Vec<f64> = targets.iter().map(|_| unit_draw(rng)).collect();
        let total: f64 = weights.iter().sum();
        let mut unlocked = Vec::new();
        for (&(tech, speed), &weight) in targets.iter().zip(&weights) {
            let share = if total > 0.0 { weight / total } else { 1.0 / targets.len() as f64 };
            let gathered = learner.experience.entry(tech).or_insert(0.0);
            *gathered += amount * share * speed;
            if *gathered >= self.techs[&tech].cost {
                learner.experience.remove(&tech);
                learner.unlocked.insert(tech);
                unlocked.push(tech);
            }
        }
        unlocked
    }

    /// # Research Targets
    ///
    /// The techs a researcher in an industry aims its bought research at,
    /// at most `count` of them.
    ///
    /// `categories` is the industry: every category on the researcher's
    /// lines. A candidate is a tech none of `holders` knows, a firm passing
    /// its own state and its market's, that shares a category with the
    /// industry, see [`Technology::shares_category`], and whose
    /// [`Self::learn_speed`] is above 0, so research toward it is not lost.
    /// The candidates go lowest [`Technology::tier`] first, and the lowest
    /// id breaks a tie. Returns the first `count` of them.
    pub fn research_targets(&self, categories: &[String], holders: &[&TechState], count: usize) -> Vec<usize> {
        if categories.is_empty() || count == 0 {
            return Vec::new();
        }
        let mut candidates: Vec<(usize, usize)> = self
            .techs
            .values()
            .filter(|tech| !self.is_known(tech.id, holders) && tech.shares_category(categories))
            .filter(|tech| self.learn_speed(tech.id, holders) > 0.0)
            .map(|tech| (tech.tier, tech.id))
            .collect();
        candidates.sort_unstable();
        candidates.into_iter().take(count).map(|(_, id)| id).collect()
    }

    /// # Research
    ///
    /// Turns `bought` units of research into experience for `learner`, and
    /// unlocks what it pays for.
    ///
    /// `shared` is tech the learner also uses, the market's for a firm.
    /// The day's research is worth [`research_experience`] of `bought`,
    /// split equally over `targets`. Each target keeps its share times its
    /// [`Self::learn_speed`] over the learner and `shared`, so a tech
    /// missing parents learns slower. A target already known, or not in the
    /// tree, keeps none of its share. A target whose experience reaches its
    /// [`Technology::cost`] is unlocked for the learner and its experience
    /// is cleared.
    ///
    /// Returns the techs unlocked, in `targets` order.
    pub fn research(
        &self,
        learner: &mut TechState,
        shared: Option<&TechState>,
        targets: &[usize],
        bought: f64,
    ) -> Vec<usize> {
        self.research_experience_for(learner, shared, targets, research_experience(bought))
    }

    /// # Research Experience For
    ///
    /// Gives `learner` `experience` toward `targets`, split as
    /// [`Self::research`] splits a day's research.
    ///
    /// The experience is split equally over `targets`, and each target keeps
    /// its share times its [`Self::learn_speed`]. A caller that turns several
    /// research goods into experience on one day passes each good's part of
    /// the day's experience, see [`research_experience`]. Returns the techs
    /// unlocked, in `targets` order.
    pub fn research_experience_for(
        &self,
        learner: &mut TechState,
        shared: Option<&TechState>,
        targets: &[usize],
        experience: f64,
    ) -> Vec<usize> {
        if targets.is_empty() || !(experience.is_finite() && experience > 0.0) {
            return Vec::new();
        }
        let share = experience / targets.len() as f64;
        let mut unlocked = Vec::new();
        for &tech in targets {
            let speed = {
                let mut holders: Vec<&TechState> = vec![&*learner];
                holders.extend(shared);
                if self.is_known(tech, &holders) { 0.0 } else { self.learn_speed(tech, &holders) }
            };
            if speed <= 0.0 {
                continue;
            }
            let gathered = learner.experience.entry(tech).or_insert(0.0);
            *gathered += share * speed;
            if *gathered >= self.techs[&tech].cost {
                learner.experience.remove(&tech);
                learner.unlocked.insert(tech);
                unlocked.push(tech);
            }
        }
        unlocked
    }

    /// # Spread Day
    ///
    /// Moves techs firms know one day closer to their `market`.
    ///
    /// `holders` counts, for each tech, the firms that know it. A tech the
    /// market does not know gains `holders / spread_days` of `progress` a
    /// day, so one holder takes `spread_days` days and two take half that.
    /// At 1 the market knows it and its progress is cleared. Progress of a
    /// tech the market already knows is cleared, and a tech with no holder
    /// keeps its progress. Returns the techs the market got today, in id
    /// order.
    pub fn spread_day(
        &self,
        market: &mut TechState,
        progress: &mut BTreeMap<usize, f64>,
        holders: &BTreeMap<usize, usize>,
        spread_days: f64,
    ) -> Vec<usize> {
        debug_assert!(spread_days.is_finite() && spread_days > 0.0);
        progress.retain(|&tech, _| !self.is_known(tech, &[&*market]));
        let mut reached = Vec::new();
        for (&tech, &count) in holders {
            if count == 0 || self.is_known(tech, &[&*market]) {
                continue;
            }
            let row = progress.entry(tech).or_insert(0.0);
            *row += count as f64 / spread_days;
            if *row >= 1.0 - 1e-9 {
                progress.remove(&tech);
                market.unlocked.insert(tech);
                market.experience.remove(&tech);
                reached.push(tech);
            }
        }
        reached
    }
}

/// # Research Experience
///
/// Experience one day's `bought` research is worth: `log2(1 + bought)`.
/// It grows without end, but each doubling of what is bought adds only one
/// more unit. Nothing bought, or a value that is not finite, is worth 0.
/// Returns that experience.
pub fn research_experience(bought: f64) -> f64 {
    if !(bought.is_finite() && bought > 0.0) {
        return 0.0;
    }
    (1.0 + bought).log2()
}

/// # Unit Draw
///
/// A draw in [0, 1] from `rng`. Returns it.
fn unit_draw(rng: &mut dyn RngCore) -> f64 {
    (rng.next_u64() as f64) / (u64::MAX as f64)
}

/// # Lock Behind
///
/// Test helper: adds tech §tech§, costing 10 experience with the one
/// category "test", that locks §processes§ and §goods§, and links the
/// tree. Panics when the tech does not link.
#[cfg(test)]
pub(crate) fn lock_behind(factuals: &mut crate::game::factuals::Factuals, tech: usize, processes: &[usize], goods: &[usize]) {
    let mut row = Technology::new(tech, format!("tech {tech}"), 10.0, &["test"]);
    row.processes = processes.to_vec();
    row.goods = goods.to_vec();
    factuals.tech_tree.insert_techs(BTreeMap::from([(tech, row)])).expect("new tech id");
    factuals.link_techs().expect("tech links");
}

#[cfg(test)]
mod tech_tree_should {
    use std::collections::BTreeMap;

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use super::{TechState, TechTree};
    use crate::game::factuals::{Factuals, FactualsLoadError};
    use crate::game::process::Process;
    use crate::game::tech::Technology;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// Ore is open. Steel and tools are locked: tech 2 lists make steel,
    /// and make tools names tech 3 itself. §extra§ is added to the
    /// document.
    fn world(techs: &str, extra: &str) -> Result<Factuals, FactualsLoadError> {
        let doc = format!(
            r#"
[[goods]]
id = 0
name = "time"
mass = 0.0
volume = 0.0

[[goods]]
id = 1
name = "ore"
mass = 1.0
volume = 0.001

[[goods]]
id = 2
name = "steel"
mass = 1.0
volume = 0.001

[[goods]]
id = 3
name = "tools"
mass = 1.0
volume = 0.001

[[processes]]
id = 10
name = "dig ore"
categories = ["metal"]
inputs = [{{ good = 0, amount = 1.0 }}]
outputs = [{{ good = 1, amount = 1.0 }}]

[[processes]]
id = 11
name = "make steel"
categories = ["metal"]
inputs = [{{ good = 0, amount = 1.0 }}, {{ good = 1, amount = 2.0 }}]
outputs = [{{ good = 2, amount = 1.0 }}]

[[processes]]
id = 12
name = "make tools"
categories = ["tools"]
tech_source = 3
inputs = [{{ good = 0, amount = 1.0 }}, {{ good = 2, amount = 1.0 }}]
outputs = [{{ good = 3, amount = 1.0 }}]
{extra}
{techs}"#
        );
        Factuals::load_from_toml(&doc)
    }

    const CHAIN: &str = r#"
[[techs]]
id = 2
name = "steelmaking"
categories = ["metal"]
cost = 10.0
goods = [2]
processes = [11]

[[techs]]
id = 3
name = "toolmaking"
categories = ["tools", "metal"]
cost = 20.0
parents = [2]
goods = [3]
"#;

    fn invalid(result: Result<Factuals, FactualsLoadError>, says: &str) {
        match result {
            Err(FactualsLoadError::InvalidTech(msg)) => assert!(msg.contains(says), "{msg}"),
            other => panic!("expected an invalid tech saying {says}, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn load_a_tech_chain_and_link_it_to_its_goods_and_processes() {
        let factuals = world(CHAIN, "").expect("world");
        let tree = &factuals.tech_tree;
        assert_eq!(factuals.processes[&10].tech_source, 0);
        assert_eq!(factuals.processes[&11].tech_source, 2);
        assert_eq!(factuals.processes[&12].tech_source, 3);
        assert_eq!(factuals.processes[&11].categories, vec!["metal".to_string()]);
        let steel = tree.get_tech(2).unwrap();
        assert_eq!(steel.children, vec![3]);
        assert_eq!(steel.processes, vec![11]);
        assert_eq!(steel.tier, 0);
        let tools = tree.get_tech(3).unwrap();
        assert_eq!(tools.processes, vec![12]);
        assert_eq!(tools.tier, 1);
        assert_eq!(tools.categories, vec!["tools".to_string(), "metal".to_string()]);
        assert_eq!(tree.good_tech(2), Some(2));
        assert_eq!(tree.good_tech(1), None);
        // Nothing is known at the start, so only the ore is open.
        let none = TechState::default();
        assert!(factuals.is_process_open(10, &[&none]));
        assert!(!factuals.is_process_open(11, &[&none]));
        assert!(factuals.is_good_open(1, &[&none]));
        assert!(!factuals.is_good_open(2, &[&none]));
    }

    #[test]
    fn reject_a_tech_that_breaks_the_tree() {
        // A good with no process of its tech to make it.
        invalid(world(&CHAIN.replace("goods = [2]", "goods = [2, 1]"), ""), "none of its processes make it");
        // A parent that is not a tech.
        invalid(world(&CHAIN.replace("parents = [2]", "parents = [9]"), ""), "not another tech");
        // Parents that loop.
        let looped = CHAIN.replace("goods = [2]", "parents = [3]\ngoods = [2]");
        invalid(world(&looped, ""), "its own ancestor");
        // A process locked behind two techs.
        invalid(world(&CHAIN.replace("processes = [11]", "processes = [11, 12]"), ""), "both tech");
        // A process naming a tech that does not exist.
        invalid(world(&CHAIN.replace("id = 3\n", "id = 4\n"), ""), "not loaded");
        // An open process that makes a locked good.
        let open = r#"
[[processes]]
id = 13
name = "make steel by hand"
inputs = [{ good = 0, amount = 1.0 }]
outputs = [{ good = 2, amount = 1.0 }]
"#;
        invalid(world(CHAIN, open), "open from the start but makes good 2");
        // A tech with id 0, or no cost.
        assert!(world(&CHAIN.replace("id = 2\n", "id = 0\n"), "").is_err());
        assert!(world(&CHAIN.replace("cost = 10.0", "cost = 0.0"), "").is_err());
    }

    /// Two metal techs and a cloth tech, none with parents, each costing
    /// 100, and a metal process.
    fn split_tree() -> (TechTree, Process) {
        let mut tree = TechTree::new();
        let techs = BTreeMap::from([
            (1, Technology::new(1, "a", 100.0, &["metal"])),
            (2, Technology::new(2, "b", 100.0, &["metal", "tools"])),
            (3, Technology::new(3, "c", 100.0, &["cloth"])),
        ]);
        tree.insert_techs(techs).unwrap();
        let mut process = Process::new(10, "smelt", 0);
        process.categories = vec!["metal".into()];
        (tree, process)
    }

    #[test]
    fn split_a_run_s_experience_at_random_over_every_target() {
        let (tree, process) = split_tree();
        let mut state = TechState::default();
        let unlocked = tree.learn(&mut state, None, &process, 10.0, &mut StdRng::seed_from_u64(1));
        assert!(unlocked.is_empty());
        let (a, b) = (state.experience_toward(1), state.experience_toward(2));
        // Both metal techs get some, the cloth tech none, and none is lost.
        assert!(a > 0.0 && b > 0.0, "{a} {b}");
        near(a + b, 10.0);
        assert_eq!(state.experience_toward(3), 0.0);
        // The same seed splits the same way.
        let mut again = TechState::default();
        tree.learn(&mut again, None, &process, 10.0, &mut StdRng::seed_from_u64(1));
        assert_eq!(again, state);
        // A process with no category teaches nothing.
        let mut bare = TechState::default();
        tree.learn(&mut bare, None, &Process::new(11, "bare", 0), 10.0, &mut StdRng::seed_from_u64(1));
        assert!(bare.experience.is_empty());
    }

    #[test]
    fn learn_a_tech_at_the_share_of_its_parents_known() {
        // Tech 3 needs 1 and 2. Only 1 is known, so a run counts half.
        let mut tree = TechTree::new();
        let mut child = Technology::new(3, "child", 100.0, &["metal"]);
        child.parents = vec![1, 2];
        tree.insert_techs(BTreeMap::from([
            (1, Technology::new(1, "p1", 100.0, &["cloth"])),
            (2, Technology::new(2, "p2", 100.0, &["cloth"])),
            (3, child),
        ]))
        .unwrap();
        let mut process = Process::new(10, "smelt", 0);
        process.categories = vec!["metal".into()];
        // Knowing no parent, the run teaches nothing.
        let mut state = TechState::default();
        assert!(tree.targets(&process, &[&state]).is_empty());
        tree.learn(&mut state, None, &process, 10.0, &mut StdRng::seed_from_u64(3));
        assert_eq!(state.experience_toward(3), 0.0);
        // One of two parents known: half speed.
        state.unlocked.insert(1);
        near(tree.learn_speed(3, &[&state]), 0.5);
        tree.learn(&mut state, None, &process, 10.0, &mut StdRng::seed_from_u64(3));
        near(state.experience_toward(3), 5.0);
        // A firm counts the parent its market knows.
        let mut market = TechState::default();
        market.unlocked.insert(2);
        let mut firm = TechState::default();
        firm.unlocked.insert(1);
        tree.learn(&mut firm, Some(&market), &process, 10.0, &mut StdRng::seed_from_u64(3));
        near(firm.experience_toward(3), 10.0);
    }

    #[test]
    fn turn_bought_research_into_log2_of_one_plus_the_units() {
        use super::research_experience;
        near(research_experience(0.0), 0.0);
        near(research_experience(-2.0), 0.0);
        near(research_experience(f64::NAN), 0.0);
        near(research_experience(1.0), 1.0);
        near(research_experience(3.0), 2.0);
        near(research_experience(7.0), 3.0);
        // Each doubling adds one more unit, without end.
        near(research_experience(1023.0), 10.0);
        // A tech with no parents keeps all of it.
        let (tree, _) = split_tree();
        let mut state = TechState::default();
        assert!(tree.research(&mut state, None, &[1], 3.0).is_empty());
        near(state.experience_toward(1), 2.0);
        // Two targets split it equally.
        let mut both = TechState::default();
        tree.research(&mut both, None, &[1, 2], 7.0);
        near(both.experience_toward(1), 1.5);
        near(both.experience_toward(2), 1.5);
        // Nothing bought, or no target, teaches nothing.
        let mut none = TechState::default();
        assert!(tree.research(&mut none, None, &[1], 0.0).is_empty());
        assert!(tree.research(&mut none, None, &[], 5.0).is_empty());
        assert!(none.experience.is_empty());
        // Research that reaches the cost unlocks the tech and clears it.
        let mut rich = TechState::default();
        rich.experience.insert(1, 99.0);
        assert_eq!(tree.research(&mut rich, None, &[1], 1.0), vec![1]);
        assert!(rich.knows(1));
        assert_eq!(rich.experience_toward(1), 0.0);
    }

    #[test]
    fn slow_research_toward_a_tech_by_the_share_of_its_parents_known() {
        // Tech 3 needs 1 and 2. Each day's research is 2 experience.
        let mut tree = TechTree::new();
        let mut child = Technology::new(3, "child", 100.0, &["metal"]);
        child.parents = vec![1, 2];
        tree.insert_techs(BTreeMap::from([
            (1, Technology::new(1, "p1", 100.0, &["cloth"])),
            (2, Technology::new(2, "p2", 100.0, &["cloth"])),
            (3, child),
        ]))
        .unwrap();
        // No parent known: the research is lost.
        let mut state = TechState::default();
        tree.research(&mut state, None, &[3], 3.0);
        assert_eq!(state.experience_toward(3), 0.0);
        // One of two parents known: half speed.
        state.unlocked.insert(1);
        tree.research(&mut state, None, &[3], 3.0);
        near(state.experience_toward(3), 1.0);
        // A firm counts the parent its market knows: full speed.
        let mut market = TechState::default();
        market.unlocked.insert(2);
        let mut firm = TechState::default();
        firm.unlocked.insert(1);
        tree.research(&mut firm, Some(&market), &[3], 3.0);
        near(firm.experience_toward(3), 2.0);
        // A target the market already knows keeps nothing.
        let mut known = TechState::default();
        tree.research(&mut known, Some(&market), &[2], 3.0);
        assert_eq!(known.experience_toward(2), 0.0);
    }

    #[test]
    fn aim_research_at_the_lowest_tier_unknown_tech_in_the_industry() {
        // Metal: 1 and 2 are tier 0, 3 is tier 1 under 1, and 5 is tier 2
        // under 3. Cloth: 4 is tier 0, out of the industry.
        let mut tree = TechTree::new();
        let mut three = Technology::new(3, "three", 10.0, &["metal"]);
        three.parents = vec![1];
        let mut five = Technology::new(5, "five", 10.0, &["metal"]);
        five.parents = vec![3];
        tree.insert_techs(BTreeMap::from([
            (1, Technology::new(1, "one", 10.0, &["metal"])),
            (2, Technology::new(2, "two", 10.0, &["metal", "tools"])),
            (3, three),
            (4, Technology::new(4, "four", 10.0, &["cloth"])),
            (5, five),
        ]))
        .unwrap();
        let metal = vec!["metal".to_string()];
        let none = TechState::default();
        // Lowest tier first, lowest id on the tie.
        assert_eq!(tree.research_targets(&metal, &[&none], 1), vec![1]);
        // More focus takes the next by tier then id. Research toward 3 and
        // 5 would be lost while none of their parents is known.
        assert_eq!(tree.research_targets(&metal, &[&none], 3), vec![1, 2]);
        // A tech the market knows counts as known to the firm.
        let mut market = TechState::default();
        market.unlocked.insert(1);
        let firm = TechState::default();
        assert_eq!(tree.research_targets(&metal, &[&firm, &market], 1), vec![2]);
        // With every tier 0 metal tech known, tier 1 comes next.
        market.unlocked.insert(2);
        assert_eq!(tree.research_targets(&metal, &[&firm, &market], 2), vec![3]);
        // The firm's own tech counts too, and a known industry leaves nothing.
        let mut own = TechState::default();
        own.unlocked.extend([3, 5]);
        assert!(tree.research_targets(&metal, &[&own, &market], 1).is_empty());
        // Another industry aims elsewhere, and no industry aims nowhere.
        assert_eq!(tree.research_targets(&["cloth".to_string()], &[&none], 1), vec![4]);
        assert!(tree.research_targets(&[], &[&none], 1).is_empty());
        assert!(tree.research_targets(&metal, &[&none], 0).is_empty());
    }

    #[test]
    fn unlock_a_tech_once_its_experience_reaches_its_cost() {
        let mut factuals = world(CHAIN, "").expect("world");
        factuals.tech_tree.techs.get_mut(&2).unwrap().cost = 10.0;
        let tree = &factuals.tech_tree;
        let mut market = TechState::default();
        let mut rng = StdRng::seed_from_u64(5);
        // Dig ore is metal; tech 3 is metal too but needs tech 2 first.
        assert_eq!(tree.targets(&factuals.processes[&10], &[&market]), vec![(2, 1.0)]);
        assert!(tree.learn(&mut market, None, &factuals.processes[&10], 9.0, &mut rng).is_empty());
        near(market.experience_toward(2), 9.0);
        assert_eq!(tree.learn(&mut market, None, &factuals.processes[&10], 1.0, &mut rng), vec![2]);
        assert!(market.knows(2));
        assert_eq!(market.experience_toward(2), 0.0);
        assert!(factuals.is_process_open(11, &[&market]));
        assert!(factuals.is_good_open(2, &[&market]));
        assert!(!factuals.is_process_open(12, &[&market]));
        // Now a metal run teaches tech 3.
        assert_eq!(tree.targets(&factuals.processes[&10], &[&market]), vec![(3, 1.0)]);
    }

    #[test]
    fn spread_a_tech_over_the_spread_days_and_faster_with_more_holders() {
        let (tree, _) = split_tree();
        let mut market = TechState::default();
        let mut progress = BTreeMap::new();
        let one = BTreeMap::from([(1, 1)]);
        for _ in 0..999 {
            assert!(tree.spread_day(&mut market, &mut progress, &one, 1000.0).is_empty());
        }
        assert_eq!(tree.spread_day(&mut market, &mut progress, &one, 1000.0), vec![1]);
        assert!(market.knows(1));
        assert!(progress.is_empty());
        // Two holders take half the days.
        let two = BTreeMap::from([(2, 2)]);
        let mut days = 0;
        while !market.knows(2) {
            tree.spread_day(&mut market, &mut progress, &two, 1000.0);
            days += 1;
        }
        assert_eq!(days, 500);
        // A tech the market knows does not spread again.
        assert!(tree.spread_day(&mut market, &mut progress, &two, 1000.0).is_empty());
        assert!(progress.is_empty());
    }

    #[test]
    fn feature_open_and_share_cap() {
        let mut tree = TechTree::new();
        let mut root = Technology::new(100, "root", 0.0, &[]);
        root.start = true;
        root.features = vec![
            "gov:print".into(),
            "share_cap:+5".into(),
        ];
        let mut later = Technology::new(101, "future", 100.0, &["governance"]);
        later.features = vec![
            "gov:fiduciary_media".into(),
            "share_cap:*10".into(),
        ];
        tree.insert_techs(BTreeMap::from([(100, root), (101, later)])).unwrap();

        let empty = TechState::default();
        // Start tech features are open to everyone.
        assert!(tree.is_feature_open("gov:print", &[&empty]));
        // Listed only on a non-start tech: locked until known.
        assert!(!tree.is_feature_open("gov:fiduciary_media", &[&empty]));
        // Not listed on any tech: open.
        assert!(tree.is_feature_open("never_listed", &[&empty]));

        // Additive only from the start tech.
        near(tree.share_cap(&[&empty]), 10.0 + 5.0);

        // Know the later tech: multiplicative applies after additive.
        let mut known = TechState::default();
        known.unlocked.insert(101);
        assert!(tree.is_feature_open("gov:fiduciary_media", &[&known]));
        near(tree.share_cap(&[&known]), (10.0 + 5.0) * 10.0);
        near(tree.share_cap_boost(&[&known]), 5.0);
    }

    
}
