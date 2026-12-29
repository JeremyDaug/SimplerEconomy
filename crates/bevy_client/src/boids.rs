//! # Market Boids
//!
//! The 3D flocking model behind the Market Lens. Each top traded good is
//! a flock. Boids steer by separation,
//! alignment, and cohesion, and orbit a clearing core at the center.
//! Pure math on [Vec3], so the tests run without a window.

use bevy::prelude::*;

/// One boid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boid {
    pub pos: Vec3,
    pub vel: Vec3,
    /// Which flock (good) this boid belongs to.
    pub flock: usize,
    /// Stable id, so the renderer can follow one boid while others come and go.
    pub id: u64,
    /// Drawn size, 0..=1. New boids grow in and retiring boids shrink out.
    pub scale: f32,
    /// True while this boid is shrinking away before removal.
    pub retiring: bool,
}

/// Tuning for one flocking step.
#[derive(Clone, Copy, Debug)]
pub struct BoidParams {
    pub neighbor_radius: f32,
    pub separation_radius: f32,
    pub separation: f32,
    pub alignment: f32,
    pub cohesion: f32,
    /// Pull toward the flock's orbit ring around the core.
    pub orbit: f32,
    /// Radius of the clearing core boids stay out of.
    pub core_radius: f32,
    pub max_speed: f32,
    pub min_speed: f32,
}

impl Default for BoidParams {
    fn default() -> Self {
        BoidParams {
            neighbor_radius: 2.2,
            separation_radius: 0.7,
            separation: 3.0,
            alignment: 1.2,
            cohesion: 0.8,
            orbit: 1.6,
            core_radius: 1.8,
            max_speed: 3.2,
            min_speed: 1.0,
        }
    }
}

/// # Orbit Radius
///
/// The ring radius flock index prefers. Larger flocks by volume sit
/// further out, and each flock gets its own ring so flocks stay distinct.
pub fn orbit_radius(flock: usize) -> f32 {
    3.2 + flock as f32 * 0.9
}

/// # Boid Count
///
/// How many boids a good with this volume gets, 3 to 40, growing with the
/// square root of its share of the largest volume.
pub fn boid_count(volume: f64, max_volume: f64) -> usize {
    if max_volume <= 0.0 || volume <= 0.0 {
        return 3;
    }
    let share = (volume / max_volume).clamp(0.0, 1.0).sqrt();
    (3.0 + share * 37.0).round() as usize
}

/// # Step Boids
///
/// Advances every boid by dt seconds.
///
/// Each boid looks at same-flock neighbors for alignment and cohesion, at
/// all nearby boids for separation, is pushed out of the core, and is
/// steered toward circling its flock's orbit ring. Speeds are clamped.
pub fn step_boids(boids: &mut [Boid], params: &BoidParams, dt: f32) {
    let rings: Vec<f32> = (0..boids.iter().map(|b| b.flock + 1).max().unwrap_or(0)).map(orbit_radius).collect();
    step_boids_on_rings(boids, params, dt, &rings, &[]);
}

/// # Step Boids On Rings
///
/// Like [step_boids], but each flock circles the radius given in `rings`
/// (indexed by flock; missing entries fall back to [orbit_radius]) and
/// cruises at `max_speed` times `speeds[flock]` (missing entries: 1).
/// Lets the lens move a flock's ring and pace smoothly as rolling
/// volumes change rank.
pub fn step_boids_on_rings(boids: &mut [Boid], params: &BoidParams, dt: f32, rings: &[f32], speeds: &[f32]) {
    let before = boids.to_vec();
    for (i, boid) in boids.iter_mut().enumerate() {
        let mut sep = Vec3::ZERO;
        let mut align = Vec3::ZERO;
        let mut center = Vec3::ZERO;
        let mut flock_n = 0.0;
        for (j, other) in before.iter().enumerate() {
            if i == j {
                continue;
            }
            let offset = boid.pos - other.pos;
            let dist = offset.length();
            if dist < params.separation_radius && dist > 1e-5 {
                sep += offset / (dist * dist);
            }
            if other.flock == boid.flock && dist < params.neighbor_radius {
                align += other.vel;
                center += other.pos;
                flock_n += 1.0;
            }
        }
        let mut accel = sep * params.separation;
        if flock_n > 0.0 {
            accel += (align / flock_n - boid.vel) * params.alignment;
            accel += (center / flock_n - boid.pos) * params.cohesion;
        }

        // Orbit: move tangentially around the y axis, and pull back to the ring.
        let flat = Vec3::new(boid.pos.x, 0.0, boid.pos.z);
        let radial = flat.normalize_or_zero();
        let tangent = Vec3::Y.cross(radial);
        let ring = rings.get(boid.flock).copied().unwrap_or_else(|| orbit_radius(boid.flock));
        let pace = speeds.get(boid.flock).copied().unwrap_or(1.0);
        let height_pull = Vec3::new(0.0, -boid.pos.y * 0.6, 0.0);
        accel += (tangent * params.max_speed * 0.8 * pace + radial * (ring - flat.length()) * 1.5 + height_pull - boid.vel * 0.3)
            * params.orbit;

        // Keep out of the clearing core.
        let r = boid.pos.length();
        if r < params.core_radius && r > 1e-5 {
            accel += boid.pos / r * (params.core_radius - r) * 6.0;
        }

        boid.vel += accel * dt;
        let speed = boid.vel.length();
        if speed > params.max_speed {
            boid.vel *= params.max_speed / speed;
        } else if speed < params.min_speed && speed > 1e-5 {
            boid.vel *= params.min_speed / speed;
        }
        boid.pos += boid.vel * dt;
    }
}


// ---------- Living chart ----------

/// # Actor Kind
///
/// Which kind of actor a boid stands for. The kind picks the boid's shape:
/// pops are points (cones), firms bricks, government stars, institutions
/// cylinders, and the foreign market cut-out diamonds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActorKind {
    Pop,
    Firm,
    Government,
    Institution,
    Foreign,
}

impl ActorKind {
    pub const ALL: [ActorKind; 5] = [ActorKind::Pop, ActorKind::Firm, ActorKind::Government, ActorKind::Institution, ActorKind::Foreign];

    pub fn index(self) -> usize {
        ActorKind::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }

    pub fn name(self) -> &'static str {
        match self {
            ActorKind::Pop => "Pops",
            ActorKind::Firm => "Firms",
            ActorKind::Government => "Government",
            ActorKind::Institution => "Institutions",
            ActorKind::Foreign => "Foreign",
        }
    }

    /// Shape word for legends.
    pub fn shape(self) -> &'static str {
        match self {
            ActorKind::Pop => "point",
            ActorKind::Firm => "brick",
            ActorKind::Government => "star",
            ActorKind::Institution => "cylinder",
            ActorKind::Foreign => "diamond",
        }
    }
}

/// # Market Role
///
/// Whether a boid buys or sells its good. Buyers ride at the front of the
/// flock's local motion, sellers at the back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarketRole {
    Buyer,
    Seller,
}

impl MarketRole {
    pub const ALL: [MarketRole; 2] = [MarketRole::Buyer, MarketRole::Seller];

    /// +1 for buyers (front), -1 for sellers (back).
    pub fn front(self) -> f32 {
        match self {
            MarketRole::Buyer => 1.0,
            MarketRole::Seller => -1.0,
        }
    }
}

/// Most boids drawn for one actor kind and role.
pub const MAX_ROLE_BOIDS: usize = 5;

/// # Log Boid Count
///
/// Boids drawn for a participant count: 0 for none, otherwise
/// 1 + ln(1 + count), rounded, clamped to 1..=5 so ~30 goods stay readable.
pub fn log_boid_count(count: u32) -> usize {
    if count == 0 {
        0
    } else {
        ((1.0 + (1.0 + count as f64).ln()).round() as usize).clamp(1, MAX_ROLE_BOIDS)
    }
}

/// # Log Boid Size
///
/// Drawn size multiplier from rolling volume, growing with ln(1 + volume).
pub fn log_boid_size(volume: f64) -> f32 {
    (0.7 + 0.16 * (1.0 + volume.max(0.0)).ln() as f32).clamp(0.6, 1.9)
}

/// Half width and half height of the chart plane, in world units.
pub const CHART_HALF_W: f32 = 12.0;
pub const CHART_HALF_H: f32 = 7.0;

/// Natural log of a positive quantity, with a floor so zeros stay finite.
pub fn log_axis(v: f64) -> f64 {
    v.max(1e-4).ln()
}

/// # Map Axis
///
/// Maps a value's log onto [-half, half] across the log range lo..hi.
pub fn map_axis(v: f64, lo: f64, hi: f64, half: f32) -> f32 {
    let lv = log_axis(v);
    let t = if (hi - lo).abs() < 1e-9 { 0.5 } else { ((lv - lo) / (hi - lo)).clamp(0.0, 1.0) };
    ((t as f32) * 2.0 - 1.0) * half
}

/// # Chart X Value
///
/// Rolling production, falling back to rolling volume when nothing is made.
pub fn chart_x_value(rolling_production: f64, rolling_volume: f64) -> f64 {
    if rolling_production > 0.0 { rolling_production } else { rolling_volume }
}

/// # Depth Offset
///
/// A gentle deterministic depth per good so overlapping flocks separate.
pub fn depth_offset(good: usize) -> f32 {
    ((good.wrapping_mul(37) % 7) as f32 - 3.0) * 0.3
}

/// # Roving Offset
///
/// Where a flock's local target sits relative to its chart anchor at time
/// t: a gentle vertical and depth weave with only a small forward surge,
/// so the target never travels backward and paused flocks keep a moving
/// target fixed relative to the other goods.
pub fn roving_offset(t: f32, good: usize) -> Vec3 {
    let ph = t * 0.9 + good as f32 * 1.3;
    Vec3::new(ph.sin() * 0.12, (ph * 1.6).sin() * 0.26, (ph * 0.7).cos() * 0.1)
}

/// # Roving Heading
///
/// The flock's local "front". Always +X: flocks travel left to right and
/// never turn back, so buyers stay on the +X side and sellers on the -X side.
pub fn roving_heading(_t: f32, _good: usize) -> Vec3 {
    Vec3::X
}

/// How far behind the leading point buyers hold station.
pub const BUYER_TRAIL: f32 = 0.5;

/// How far behind the leading point sellers hold station, in the slipstream.
pub const SELLER_TRAIL: f32 = 1.45;

/// Half-length of the stretch one role group spreads along behind the leader.
pub const DRAFT_HALF: f32 = 0.32;

/// Forward (+X) thrust of a boid swimming against the current, used for facing.
pub const SWIM_THRUST: f32 = 1.0;

/// # Role Slot
///
/// The station a boid of this kind and role holds in the streamer trailing
/// behind the leading point: buyers just behind the leader, sellers further
/// back in the slipstream, with government, institutions, and foreign nudged
/// to the flanks.
pub fn role_slot(leader: Vec3, heading: Vec3, kind: ActorKind, role: MarketRole) -> Vec3 {
    streamer_slot(leader, heading, kind, role, 0.5)
}

/// # Streamer Slot
///
/// Like [role_slot], with an explicit spread (0..1) that spaces members of
/// one group along and across the streamer so they do not stack.
pub fn streamer_slot(leader: Vec3, heading: Vec3, kind: ActorKind, role: MarketRole, spread: f32) -> Vec3 {
    let heading = if heading.length_squared() < 1e-6 { Vec3::X } else { heading.normalize() };
    let side = Vec3::new(-heading.y, heading.x, 0.0);
    let flank = match kind {
        ActorKind::Government => 0.3,
        ActorKind::Institution => -0.3,
        ActorKind::Foreign => 0.0,
        _ => 0.0,
    };
    let spread = spread.clamp(0.0, 1.0);
    let trail = match role {
        MarketRole::Buyer => BUYER_TRAIL,
        MarketRole::Seller => SELLER_TRAIL,
    } + (spread - 0.5) * DRAFT_HALF * 2.0;
    let lane = (spread - 0.5) * 0.5;
    leader - heading * trail + side * (flank + lane)
}

/// Stable 0..1 spread for a boid id.
pub fn id_spread(id: u64) -> f32 {
    (id.wrapping_mul(2_654_435_761) % 1000) as f32 / 999.0
}

/// Stable phase offset for a boid id.
pub fn id_phase(id: u64) -> f32 {
    (id.wrapping_mul(40_503) % 6283) as f32 / 1000.0
}

/// # Streamer Weave
///
/// Gentle phase-offset harmonic weave of one boid around its station at
/// time t: a small forward surge and drift back along X, and smooth
/// undulation in Y and Z, like a ribbon holding in a steady current.
pub fn streamer_weave(t: f32, id: u64) -> Vec3 {
    let ph = id_phase(id);
    Vec3::new((t * 1.1 + ph).sin() * 0.14, (t * 1.5 + ph * 1.3).sin() * 0.09, (t * 0.8 + ph * 0.7).cos() * 0.06)
}

/// # Forward Facing
///
/// The direction a chart boid is drawn facing: its apparent swimming
/// vector, the forward thrust against the current plus its local motion,
/// always pointing +X and never flipping backward, with subtle pitch and
/// yaw into its vertical and depth undulation.
pub fn forward_facing(vel: Vec3) -> Vec3 {
    let v = if vel.is_finite() { vel } else { Vec3::ZERO };
    Vec3::new(SWIM_THRUST + v.x.clamp(-0.5, 0.8), v.y.clamp(-0.5, 0.5), v.z.clamp(-0.5, 0.5)).normalize()
}

/// One chart boid's identity for steering.
#[derive(Clone, Copy, Debug)]
pub struct ChartBoid {
    pub pos: Vec3,
    pub vel: Vec3,
    pub flock: usize,
    pub kind: ActorKind,
    pub role: MarketRole,
    /// Stable id, used for the station spread and weave phase.
    pub id: u64,
}

/// # Step Chart Boids
///
/// Advances chart boids in the streamer model. leaders (indexed by flock)
/// are the leading points each flock follows. A steady current carries the
/// water leftward while every boid swims rightward against it, holding
/// station in the streamer trailing behind its leader. Each boid is sprung
/// toward its station plus a gentle harmonic weave, softly separated from
/// neighbors and aligned with same-flock neighbors. Nothing wraps,
/// teleports, or pops: motion is a continuous integration of velocity, and
/// the per-step displacement is bounded. clock is wall-clock time, so the
/// weave continues while paused.
pub fn step_chart_boids(boids: &mut [ChartBoid], leaders: &[Vec3], _headings: &[Vec3], clock: f32, dt: f32) {
    let before = boids.to_vec();
    let max_speed = 2.4;
    let dt = dt.clamp(0.0, 0.05);
    // Neighbors are only looked for inside the boid's own flock, so the
    // pair loop is per flock instead of across every boid on the chart.
    let mut by_flock: Vec<Vec<usize>> = vec![Vec::new(); leaders.len()];
    for (j, other) in before.iter().enumerate() {
        if other.flock < by_flock.len() {
            by_flock[other.flock].push(j);
        }
    }
    for (i, boid) in boids.iter_mut().enumerate() {
        let mut sep = Vec3::ZERO;
        let mut align = Vec3::ZERO;
        let mut n = 0.0;
        let neighbors: &[usize] = by_flock.get(boid.flock).map(|v| v.as_slice()).unwrap_or(&[]);
        for &j in neighbors {
            if i == j {
                continue;
            }
            let other = &before[j];
            let offset = boid.pos - other.pos;
            let dist = offset.length();
            if dist < 0.34 && dist > 1e-5 {
                sep += offset / dist * (0.34 - dist) / 0.34;
            }
            if other.flock == boid.flock && dist < 1.4 {
                align += other.vel;
                n += 1.0;
            }
        }
        let leader = leaders.get(boid.flock).copied().unwrap_or(Vec3::ZERO);
        let station = streamer_slot(leader, Vec3::X, boid.kind, boid.role, id_spread(boid.id)) + streamer_weave(clock, boid.id);
        let mut accel = (station - boid.pos) * 6.0 - boid.vel * 4.2;
        accel += sep * 1.6;
        if n > 0.0 {
            accel += (align / n - boid.vel) * 0.6;
        }
        boid.vel += accel * dt;
        let speed = boid.vel.length();
        if speed > max_speed {
            boid.vel *= max_speed / speed;
        }
        boid.pos += boid.vel * dt;
        // Safety leash only for boids left far behind by a big anchor jump
        // (for example an axis rescale): ease them back, never teleport.
        let rel = boid.pos - leader;
        if rel.length() > 4.0 {
            boid.pos = leader + rel * (1.0 - (dt * 3.0).min(0.5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Boid> {
        let mut out = Vec::new();
        for flock in 0..3 {
            for k in 0..12 {
                let a = k as f32 * 0.9 + flock as f32;
                let r = orbit_radius(flock) + (k % 3) as f32 * 0.3;
                out.push(Boid {
                    pos: Vec3::new(r * a.cos(), ((k % 5) as f32 - 2.0) * 0.3, r * a.sin()),
                    vel: Vec3::new(-a.sin(), 0.0, a.cos()) * 2.0,
                    flock,
                    id: 0,
                    scale: 1.0,
                    retiring: false,
                });
            }
        }
        out
    }

    #[test]
    fn boids_stay_finite_and_speed_limited() {
        let mut boids = sample();
        let params = BoidParams::default();
        for _ in 0..600 {
            step_boids(&mut boids, &params, 1.0 / 60.0);
        }
        for b in &boids {
            assert!(b.pos.is_finite() && b.vel.is_finite());
            assert!(b.vel.length() <= params.max_speed + 1e-3);
            assert!(b.pos.length() < 30.0, "boid flew off: {:?}", b.pos);
        }
    }

    #[test]
    fn overlapping_boids_separate() {
        let params = BoidParams { orbit: 0.0, ..Default::default() };
        let mut boids = vec![
            Boid { pos: Vec3::new(5.0, 0.0, 0.0), vel: Vec3::X, flock: 0, id: 0, scale: 1.0, retiring: false },
            Boid { pos: Vec3::new(5.1, 0.0, 0.0), vel: Vec3::X, flock: 1, id: 1, scale: 1.0, retiring: false },
        ];
        let before = (boids[1].pos - boids[0].pos).length();
        for _ in 0..10 {
            step_boids(&mut boids, &params, 1.0 / 60.0);
        }
        assert!((boids[1].pos - boids[0].pos).length() > before);
    }

    #[test]
    fn boid_count_grows_with_volume() {
        assert_eq!(boid_count(0.0, 100.0), 3);
        assert!(boid_count(10.0, 100.0) < boid_count(100.0, 100.0));
        assert_eq!(boid_count(100.0, 100.0), 40);
    }
}

#[cfg(test)]
mod chart_tests {
    use super::*;

    #[test]
    fn log_count_and_size_scale_logarithmically() {
        assert_eq!(log_boid_count(0), 0);
        assert_eq!(log_boid_count(1), 2);
        assert!(log_boid_count(10) > log_boid_count(1));
        assert!(log_boid_count(100) > log_boid_count(10));
        assert!(log_boid_count(100_000) <= MAX_ROLE_BOIDS);
        assert_eq!(MAX_ROLE_BOIDS, 5);
        assert!(log_boid_size(1.0) < log_boid_size(100.0));
        assert!(log_boid_size(1e9) <= 1.9);
    }

    #[test]
    fn chart_mapping_is_monotonic_in_log_space() {
        let lo = log_axis(0.01);
        let hi = log_axis(100.0);
        let a = map_axis(0.01, lo, hi, CHART_HALF_H);
        let b = map_axis(1.0, lo, hi, CHART_HALF_H);
        let c = map_axis(100.0, lo, hi, CHART_HALF_H);
        assert!((a + CHART_HALF_H).abs() < 1e-3);
        assert!(a < b && b < c);
        assert!((c - CHART_HALF_H).abs() < 1e-3);
        assert_eq!(chart_x_value(0.0, 12.0), 12.0);
        assert_eq!(chart_x_value(5.0, 12.0), 5.0);
    }

    #[test]
    fn buyers_trail_just_behind_the_leader_and_sellers_further_back() {
        let leader = Vec3::ZERO;
        let heading = Vec3::X;
        let buyer = role_slot(leader, heading, ActorKind::Pop, MarketRole::Buyer);
        let seller = role_slot(leader, heading, ActorKind::Firm, MarketRole::Seller);
        assert!(buyer.x < leader.x, "buyers trail behind the leading point");
        assert!(seller.x < buyer.x, "sellers trail behind buyers");
        // Same role, different actor kinds share the front/back side.
        let firm_buyer = role_slot(leader, heading, ActorKind::Firm, MarketRole::Buyer);
        assert!(firm_buyer.x < leader.x && firm_buyer.x > seller.x);
        let gov = role_slot(leader, heading, ActorKind::Government, MarketRole::Buyer);
        assert!(gov.y.abs() > 0.0, "government rides a flank");
    }

    #[test]
    fn flocks_always_head_left_to_right() {
        for i in 0..200 {
            let t = i as f32 * 0.05;
            assert_eq!(roving_heading(t, i % 7), Vec3::X);
        }
    }

    #[test]
    fn forward_facing_never_points_backward() {
        for v in [Vec3::X, -Vec3::X, Vec3::new(-2.0, 0.5, -0.3), Vec3::new(0.0, -1.0, 0.0), Vec3::ZERO, Vec3::new(-50.0, 3.0, 0.0)] {
            assert!(forward_facing(v).x > 0.0, "{v:?}");
        }
    }

    fn streamer_sample() -> Vec<ChartBoid> {
        let mut boids = Vec::new();
        let mut id = 0;
        for flock in 0..3 {
            for k in 0..8 {
                id += 1;
                let role = if k % 2 == 0 { MarketRole::Buyer } else { MarketRole::Seller };
                let kind = ActorKind::ALL[k % 5];
                let x = flock as f32 * 4.0 + (k as f32 - 4.0) * 0.2;
                boids.push(ChartBoid { pos: Vec3::new(x, (k as f32) * 0.1, 0.0), vel: Vec3::ZERO, flock, kind, role, id });
            }
        }
        boids
    }

    #[test]
    fn streamer_boids_move_continuously_behind_the_leader_with_buyers_ahead_of_sellers() {
        let mut boids = streamer_sample();
        let leaders: Vec<Vec3> = (0..3).map(|f| Vec3::new(f as f32 * 4.0, 0.0, 0.0)).collect();
        let headings = vec![Vec3::X; 3];
        let dt = 1.0 / 60.0;
        let mut prev: Vec<Vec3> = boids.iter().map(|b| b.pos).collect();
        let mut moved = 0;
        let mut steps = 0;
        let mut buyer_ahead = 0;
        let mut samples = 0;
        let mut max_step = 0.0f32;
        for step in 0..1200 {
            let clock = step as f32 * dt;
            step_chart_boids(&mut boids, &leaders, &headings, clock, dt);
            for (b, p) in boids.iter().zip(prev.iter_mut()) {
                let d = (b.pos - *p).length();
                // Bounded per-step displacement: no wrap, teleport, or pop.
                assert!(d < 0.08, "boid jumped {d} in one step");
                max_step = max_step.max(d);
                if step > 180 {
                    steps += 1;
                    if d > 1e-5 {
                        moved += 1;
                    }
                }
                *p = b.pos;
                assert!(forward_facing(b.vel).x > 0.0, "boid faced backward");
                let leader = leaders[b.flock];
                // Boids spawned ahead of the leader settle back behind it.
                if step > 180 {
                    assert!(b.pos.x < leader.x + 0.05, "boid passed its leading point: {:?}", b.pos);
                }
                assert!((b.pos - leader).length() < 3.0, "boid left its streamer: {:?}", b.pos);
            }
            if step > 180 {
                for f in 0..3 {
                    let mean = |role: MarketRole| {
                        let xs: Vec<f32> = boids.iter().filter(|b| b.flock == f && b.role == role).map(|b| b.pos.x).collect();
                        xs.iter().sum::<f32>() / xs.len().max(1) as f32
                    };
                    samples += 1;
                    if mean(MarketRole::Buyer) > mean(MarketRole::Seller) {
                        buyer_ahead += 1;
                    }
                }
            }
        }
        assert!(moved as f32 / steps as f32 > 0.9, "boids keep moving smoothly: {moved}/{steps}");
        assert!(buyer_ahead as f32 / samples as f32 > 0.99, "buyers ahead of sellers: {buyer_ahead}/{samples}");
        assert!(max_step > 0.0);
    }

    #[test]
    fn streamer_follows_a_moving_leader_without_jumps() {
        let mut boids = streamer_sample();
        let dt = 1.0 / 60.0;
        let mut leaders: Vec<Vec3> = (0..3).map(|f| Vec3::new(f as f32 * 4.0, 0.0, 0.0)).collect();
        for step in 0..300 {
            step_chart_boids(&mut boids, &leaders, &[], step as f32 * dt, dt);
        }
        let mut prev: Vec<Vec3> = boids.iter().map(|b| b.pos).collect();
        for step in 300..900 {
            let clock = step as f32 * dt;
            // Leaders drift as rolling averages change.
            for (f, l) in leaders.iter_mut().enumerate() {
                l.x += 0.004;
                l.y += (clock * 0.5 + f as f32).cos() * 0.003;
            }
            step_chart_boids(&mut boids, &leaders, &[], clock, dt);
            for (b, p) in boids.iter().zip(prev.iter_mut()) {
                assert!((b.pos - *p).length() < 0.08, "boid jumped while following");
                *p = b.pos;
                assert!((b.pos - leaders[b.flock]).length() < 3.0);
            }
        }
    }

    #[test]

    fn roving_target_moves_while_anchor_stays_fixed() {
        let a = roving_offset(0.0, 3);
        let b = roving_offset(1.0, 3);
        assert!((a - b).length() > 0.05);
        assert!(a.length() < 1.0 && b.length() < 1.0);
    }

    #[test]
    fn actor_shapes_are_distinct_kinds() {
        assert_eq!(ActorKind::Pop.shape(), "point");
        assert_eq!(ActorKind::Firm.shape(), "brick");
        assert_eq!(ActorKind::Government.shape(), "star");
        assert_eq!(ActorKind::Institution.shape(), "cylinder");
        assert_eq!(ActorKind::Foreign.shape(), "diamond");
    }
}
