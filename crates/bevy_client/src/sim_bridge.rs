//! # Sim Bridge
//!
//! The boundary between the Bevy client and the SimplerEconomy sim.
//!
//! The client reads the sim only through [SimSnapshot], a plain copy of
//! the numbers the screens show, taken after each simulated day. The client
//! writes to the sim only by queueing [SimCommand]s, which
//! [SimBridge::apply] carries out. Most commands touch only the clock and
//! which world is loaded; player actions and debug console commands are
//! stubbed here so later passes have one place to add them.
//!
//! A world or scenario editor (mods, scenario files) edits data outside a
//! running game, so it gets its own unrestricted interface later rather
//! than widening [SimCommand].

use bevy::prelude::*;
use simpler_economy::game::process::ProcessTag;
use simpler_economy::playstate::PlayState;

use crate::scenario::{load_example, EXAMPLES};

/// # Sector
///
/// One region of the Home Hex. The core hex holds five; Harbor,
/// Extraction, and Agriculture sit outside its rim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sector {
    Government,
    Firms,
    Pops,
    Market,
    Player,
    Harbor,
    Extraction,
    Agriculture,
}

impl Sector {
    /// Every sector, core first.
    pub const ALL: [Sector; 8] = [
        Sector::Government,
        Sector::Firms,
        Sector::Pops,
        Sector::Market,
        Sector::Player,
        Sector::Harbor,
        Sector::Extraction,
        Sector::Agriculture,
    ];

    /// # Name
    ///
    /// The display name of this sector.
    pub fn name(self) -> &'static str {
        match self {
            Sector::Government => "Government & Institutions",
            Sector::Firms => "Industrial & Commercial Firms",
            Sector::Pops => "Residential Pops & Crafts",
            Sector::Market => "Market Plaza",
            Sector::Player => "Player Compound",
            Sector::Harbor => "Global Harbor",
            Sector::Extraction => "Extraction",
            Sector::Agriculture => "Agriculture",
        }
    }

    /// # Index
    ///
    /// This sector's position in [Sector::ALL].
    pub fn index(self) -> usize {
        Sector::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// # Good Quote
///
/// One traded good on the ticker: its name, price, units exchanged on the
/// last day, and price change since the day before.
#[derive(Clone, Debug, PartialEq)]
pub struct GoodQuote {
    pub good: usize,
    pub name: String,
    pub price: f64,
    pub volume: f64,
    pub change: f64,
}

/// # Sector Summary
///
/// The headline numbers for one sector, shown in the sector card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SectorSummary {
    /// 0..=1 activity, used to scale ambient motion such as factory smoke.
    pub activity: f32,
    pub lines: Vec<String>,
}

/// # Sim Snapshot
///
/// A read-only copy of what the UI shows from the live sim.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct SimSnapshot {
    pub day: u64,
    pub example_name: String,
    pub pops: usize,
    pub households: f64,
    pub firms: usize,
    pub nations: usize,
    pub institutions: usize,
    pub market_volume: f64,
    pub treasury: f64,
    pub currency_name: String,
    /// Top traded goods by the last day's volume, highest first.
    pub top_goods: Vec<GoodQuote>,
    pub sectors: Vec<SectorSummary>,
}

impl SimSnapshot {
    /// # Sector Summary
    ///
    /// The summary for the sector, or an empty one before the first capture.
    pub fn sector(&self, sector: Sector) -> SectorSummary {
        self.sectors.get(sector.index()).cloned().unwrap_or_default()
    }

    /// # Capture
    ///
    /// Copies the UI-facing numbers out of the play state.
    ///
    /// example_name names the loaded world. previous is the last
    /// snapshot, used for price changes. Returns the new snapshot.
    pub fn capture(state: &PlayState, example_name: &str, previous: Option<&SimSnapshot>) -> SimSnapshot {
        let market = &state.market;
        let factuals = &state.factuals;
        let currency = market.principal();
        let currency_name = currency
            .and_then(|id| factuals.get_good(id))
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "coin".into());

        let pops = state.actors.pops.len();
        let households: f64 = state.actors.pops.values().map(|p| p.demographics.household.count).sum();
        let firms = state.actors.firms.len();
        let nations = state.actors.nations.len();
        let institutions = state.actors.institutions.len();
        let treasury: f64 = match currency {
            Some(c) => state.actors.nations.values().map(|n| n.property.get(&c).copied().unwrap_or(0.0)).sum(),
            None => 0.0,
        };

        // Goods traded on the last day, currencies and time left out.
        let mut traded: Vec<(usize, f64)> = market
            .goods
            .iter()
            .filter(|(id, row)| row.volume > 0.0 && Some(**id) != currency && !factuals.is_money(**id))
            .map(|(id, row)| (*id, row.volume))
            .collect();
        traded.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        let market_volume: f64 = traded.iter().map(|(_, v)| v).sum();
        let top_goods: Vec<GoodQuote> = traded
            .iter()
            .take(8)
            .map(|&(good, volume)| {
                let price = market.price(good);
                let before = previous.and_then(|p| p.top_goods.iter().find(|q| q.good == good)).map(|q| q.price);
                GoodQuote {
                    good,
                    name: factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}")),
                    price,
                    volume,
                    change: before.map(|b| price - b).unwrap_or(0.0),
                }
            })
            .collect();

        // Count production lines by process tag, for sector activity.
        let tag_of = |process: usize, tag: ProcessTag| {
            factuals.get_process(process).map(|p| p.process_tags.iter().any(|t| std::mem::discriminant(t) == std::mem::discriminant(&tag))).unwrap_or(false)
        };
        let mut craft_lines = 0usize;
        let mut farm_pops = 0usize;
        let mut extract_lines = 0usize;
        let mut pop_coin = 0.0;
        for pop in state.actors.pops.values() {
            let mut farms = false;
            for line in pop.job.lines.iter() {
                if line.process == 0 {
                    continue;
                }
                if tag_of(line.process, ProcessTag::Craft) {
                    craft_lines += 1;
                }
                if tag_of(line.process, ProcessTag::Agricultural) {
                    farms = true;
                }
                if tag_of(line.process, ProcessTag::Extraction) {
                    extract_lines += 1;
                }
            }
            if farms {
                farm_pops += 1;
            }
            if let Some(c) = currency {
                pop_coin += pop.property.get(&c).map(|r| r.quantity).unwrap_or(0.0);
            }
        }
        let mut industrial_lines = 0usize;
        let mut firm_coin = 0.0;
        for firm in state.actors.firms.values() {
            for line in firm.production_lines() {
                if tag_of(line.process, ProcessTag::Industrial) {
                    industrial_lines += 1;
                }
                if tag_of(line.process, ProcessTag::Extraction) {
                    extract_lines += 1;
                }
            }
            if let Some(c) = currency {
                firm_coin += firm.property.get(&c).map(|r| r.quantity).unwrap_or(0.0);
            }
        }
        let border: f64 = market.external.as_ref().map(|ext| ext.rolling_border_in).unwrap_or(0.0);

        let share = |n: f64, of: f64| if of > 0.0 { (n / of).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let sectors = Sector::ALL
            .iter()
            .map(|sector| match sector {
                Sector::Government => SectorSummary {
                    activity: share((nations + institutions) as f64, 6.0),
                    lines: vec![
                        format!("Nations: {nations}"),
                        format!("Institutions: {institutions}"),
                        format!("Treasury: {treasury:.0} {currency_name}"),
                    ],
                },
                Sector::Firms => SectorSummary {
                    activity: share(firms as f64, 12.0),
                    lines: vec![
                        format!("Firms: {firms}"),
                        format!("Industrial lines: {industrial_lines}"),
                        format!("Firm coin: {firm_coin:.0} {currency_name}"),
                    ],
                },
                Sector::Pops => SectorSummary {
                    activity: share(households, 2000.0),
                    lines: vec![
                        format!("Pops: {pops}"),
                        format!("Households: {households:.0}"),
                        format!("Craft lines: {craft_lines}"),
                        format!("Pop coin: {pop_coin:.0} {currency_name}"),
                    ],
                },
                Sector::Market => SectorSummary {
                    activity: share(traded.len() as f64, 20.0),
                    lines: vec![
                        format!("Goods traded today: {}", traded.len()),
                        format!("Volume: {market_volume:.0}"),
                        match top_goods.first() {
                            Some(q) => format!("Top good: {} at {:.2}", q.name, q.price),
                            None => "Top good: none traded yet".into(),
                        },
                    ],
                },
                Sector::Player => SectorSummary {
                    activity: 0.0,
                    lines: vec!["No player holdings yet.".into(), "Player controls arrive in a later pass.".into()],
                },
                Sector::Harbor => SectorSummary {
                    activity: share(border, 100.0),
                    lines: vec![
                        format!("External market: {}", if market.external.is_some() { "open" } else { "none" }),
                        format!("Border flow: {border:.0}"),
                    ],
                },
                Sector::Extraction => SectorSummary {
                    activity: share(extract_lines as f64, 8.0),
                    lines: vec![format!("Extraction lines: {extract_lines}")],
                },
                Sector::Agriculture => SectorSummary {
                    activity: share(farm_pops as f64, 8.0),
                    lines: vec![format!("Farming pops: {farm_pops}")],
                },
            })
            .collect();

        SimSnapshot {
            day: state.turn,
            example_name: example_name.to_string(),
            pops,
            households,
            firms,
            nations,
            institutions,
            market_volume,
            treasury,
            currency_name,
            top_goods,
            sectors,
        }
    }
}

/// # Debug Command
///
/// Dev console commands. Stubs for a later pass.
#[derive(Clone, Debug, PartialEq)]
pub enum DebugCommand {
    /// Advance exactly this many days, ignoring pause.
    RunDays(u32),
    /// Set the day seed.
    SetSeed(u64),
}

/// # Player Action
///
/// Choices the player makes in a running game. Stubs for a later pass.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerAction {
    /// Placeholder until player controls are designed.
    Placeholder,
}

/// # Sim Command
///
/// The narrow write surface from the UI to the sim.
#[derive(Clone, Debug, PartialEq)]
pub enum SimCommand {
    /// Pause or resume the clock.
    SetPaused(bool),
    /// Advance one day even while paused.
    StepOnce,
    /// Speed multiplier on the base days per second.
    SetSpeed(f32),
    /// Reload the current example from day 0.
    Reset,
    /// Load an example from day 0.
    SwitchExample(usize),
    /// Start a fresh game from an example.
    NewGame(usize),
    /// A player choice. Stub: recorded, not yet applied.
    Player(PlayerAction),
    /// A dev console command. Stub: recorded, not yet applied.
    Debug(DebugCommand),
}

/// # Sim Bridge
///
/// Owns the live play state, the clock, and the queued commands.
#[derive(Resource)]
pub struct SimBridge {
    pub state: PlayState,
    pub example: usize,
    pub paused: bool,
    /// Speed multiplier: 1, 2, or 5.
    pub speed: f32,
    /// Days per second at 1x.
    pub base_days_per_second: f32,
    accumulator: f32,
    queue: Vec<SimCommand>,
    /// Stub commands received so far, kept for the later passes that apply them.
    pub deferred: Vec<SimCommand>,
    /// Set when a command fails, shown by the UI.
    pub last_error: Option<String>,
    /// Counts simulated days so the snapshot knows when to refresh.
    pub days_run: u64,
}

impl SimBridge {
    /// # New
    ///
    /// A bridge running an example, paused or not as paused says.
    pub fn new(example: usize, paused: bool) -> Self {
        let example = example % EXAMPLES.len();
        let (state, last_error) = match load_example(example) {
            Ok(state) => (state, None),
            Err(err) => {
                eprintln!("bevy_client: {err}");
                (load_example(0).expect("the first example scenario loads"), Some(err))
            }
        };
        SimBridge {
            state,
            example,
            paused,
            speed: 1.0,
            base_days_per_second: 2.0,
            accumulator: 0.0,
            queue: Vec::new(),
            deferred: Vec::new(),
            last_error,
            days_run: 0,
        }
    }

    /// # Send
    ///
    /// Queues a command for the next apply.
    pub fn send(&mut self, command: SimCommand) {
        self.queue.push(command);
    }

    /// # Example Name
    ///
    /// The display name of the loaded example.
    pub fn example_name(&self) -> &'static str {
        EXAMPLES[self.example % EXAMPLES.len()].name
    }

    /// # Load
    ///
    /// Replaces the live state with an example at day 0.
    fn load(&mut self, index: usize) {
        let index = index % EXAMPLES.len();
        match load_example(index) {
            Ok(state) => {
                self.state = state;
                self.example = index;
                self.accumulator = 0.0;
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err),
        }
    }

    /// # Apply
    ///
    /// Carries out every queued command in order. Returns true when the
    /// world was replaced (reset, switch, or new game), so callers refresh
    /// the snapshot even if the day did not change.
    pub fn apply(&mut self) -> bool {
        let mut replaced = false;
        let queue = std::mem::take(&mut self.queue);
        for command in queue {
            match command {
                SimCommand::SetPaused(paused) => self.paused = paused,
                SimCommand::StepOnce => {
                    self.state.advance_turn();
                    self.days_run += 1;
                }
                SimCommand::SetSpeed(speed) => self.speed = speed.clamp(0.25, 10.0),
                SimCommand::Reset => {
                    self.load(self.example);
                    replaced = true;
                }
                SimCommand::SwitchExample(index) => {
                    self.load(index);
                    replaced = true;
                }
                SimCommand::NewGame(index) => {
                    self.load(index);
                    self.paused = false;
                    replaced = true;
                }
                stub @ (SimCommand::Player(_) | SimCommand::Debug(_)) => self.deferred.push(stub),
            }
        }
        replaced
    }

    /// # Tick
    ///
    /// Advances the clock by dt seconds of real time, running whole days
    /// as they come due. Paused clocks run nothing. Returns the days run.
    pub fn tick(&mut self, dt: f32) -> u32 {
        if self.paused {
            return 0;
        }
        self.accumulator += dt * self.base_days_per_second * self.speed;
        let mut days = 0;
        // Cap days per frame so a slow frame does not spiral.
        while self.accumulator >= 1.0 && days < 8 {
            self.accumulator -= 1.0;
            self.state.advance_turn();
            self.days_run += 1;
            days += 1;
        }
        if self.accumulator > 8.0 {
            self.accumulator = 0.0;
        }
        days
    }
}

/// # Drive Sim
///
/// Applies queued commands, runs the clock, and refreshes [SimSnapshot]
/// when a day ran or the world was replaced.
pub fn drive_sim(time: Res<Time>, mut bridge: ResMut<SimBridge>, mut snapshot: ResMut<SimSnapshot>) {
    let replaced = bridge.apply();
    let days = bridge.tick(time.delta_secs());
    if replaced || days > 0 || snapshot.day != bridge.state.turn {
        let previous = if replaced { None } else { Some(snapshot.clone()) };
        let name = bridge.example_name();
        *snapshot = SimSnapshot::capture(&bridge.state, name, previous.as_ref());
    }
}
