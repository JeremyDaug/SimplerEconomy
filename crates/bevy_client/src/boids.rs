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

/// # Log Boid Count
///
/// Boids drawn for a participant count: 0 for none, otherwise
/// 1 + ln(1 + count), rounded, clamped to 1..=7.
pub fn log_boid_count(count: u32) -> usize {
    if count == 0 {
        0
    } else {
        ((1.0 + (1.0 + count as f64).ln()).round() as usize).clamp(1, 7)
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
/// t: a small figure-8 loop, so paused flocks keep a moving target that
/// stays fixed relative to the other goods.
pub fn roving_offset(t: f32, good: usize) -> Vec3 {
    let ph = t * 0.8 + good as f32 * 1.3;
    Vec3::new(ph.cos() * 0.55, (ph * 2.0).sin() * 0.32, 0.0)
}

/// # Roving Heading
///
/// Direction the local target is moving, the flock's local "front".
pub fn roving_heading(t: f32, good: usize) -> Vec3 {
    let ph = t * 0.8 + good as f32 * 1.3;
    Vec3::new(-ph.sin() * 0.55, (ph * 2.0).cos() * 0.64, 0.0).normalize_or_zero()
}

/// How far buyers sit ahead of, and sellers behind, the local target.
pub const ROLE_BIAS: f32 = 0.8;

/// # Role Slot
///
/// The point a boid of this kind and role gathers around: buyers ahead of
/// the target along the heading, sellers behind, with government,
/// institutions, and foreign nudged to the flanks.
pub fn role_slot(target: Vec3, heading: Vec3, kind: ActorKind, role: MarketRole) -> Vec3 {
    let side = Vec3::new(-heading.y, heading.x, 0.0);
    let flank = match kind {
        ActorKind::Government => 0.45,
        ActorKind::Institution => -0.45,
        ActorKind::Foreign => 0.0,
        _ => 0.0,
    };
    target + heading * ROLE_BIAS * role.front() + side * flank
}

/// One chart boid's identity for steering.
#[derive(Clone, Copy, Debug)]
pub struct ChartBoid {
    pub pos: Vec3,
    pub vel: Vec3,
    pub flock: usize,
    /// Local target of this boid's flock (anchor plus roving offset).
    pub kind: ActorKind,
    pub role: MarketRole,
}

/// # Step Chart Boids
///
/// Advances chart boids. targets and headings are indexed by flock.
/// Boids separate from nearby boids, align and cohere with same-flock
/// neighbors, and gather around their role slot near the flock's local
/// target, circling it gently.
pub fn step_chart_boids(boids: &mut [ChartBoid], targets: &[Vec3], headings: &[Vec3], dt: f32) {
    let before = boids.to_vec();
    let max_speed = 3.0;
    for (i, boid) in boids.iter_mut().enumerate() {
        let mut sep = Vec3::ZERO;
        let mut align = Vec3::ZERO;
        let mut n = 0.0;
        for (j, other) in before.iter().enumerate() {
            if i == j {
                continue;
            }
            let offset = boid.pos - other.pos;
            let dist = offset.length();
            if dist < 0.55 && dist > 1e-5 {
                sep += offset / (dist * dist);
            }
            if other.flock == boid.flock && dist < 2.4 {
                align += other.vel;
                n += 1.0;
            }
        }
        let mut accel = sep * 0.9;
        if n > 0.0 {
            accel += (align / n - boid.vel) * 0.6;
        }
        let target = targets.get(boid.flock).copied().unwrap_or(Vec3::ZERO);
        let heading = headings.get(boid.flock).copied().unwrap_or(Vec3::X);
        let slot = role_slot(target, heading, boid.kind, boid.role);
        let to_slot = slot - boid.pos;
        accel += to_slot * 2.2;
        // Gentle swirl around the slot, in the chart plane.
        let rel = boid.pos - slot;
        accel += Vec3::new(-rel.y, rel.x, 0.0).normalize_or_zero() * 0.8;
        // Depth stays near the target's depth.
        accel.z += (target.z - boid.pos.z) * 2.0 - boid.vel.z * 1.5;
        accel -= boid.vel * 0.9;
        boid.vel += accel * dt;
        let speed = boid.vel.length();
        if speed > max_speed {
            boid.vel *= max_speed / speed;
        }
        boid.pos += boid.vel * dt;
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
        assert!(log_boid_count(100_000) <= 7);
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
    fn buyers_sit_in_front_and_sellers_behind() {
        let target = Vec3::ZERO;
        let heading = Vec3::X;
        let buyer = role_slot(target, heading, ActorKind::Pop, MarketRole::Buyer);
        let seller = role_slot(target, heading, ActorKind::Firm, MarketRole::Seller);
        assert!(buyer.x > 0.0, "buyers ahead of the heading");
        assert!(seller.x < 0.0, "sellers behind the heading");
        // Same role, different actor kinds share the front/back side.
        let firm_buyer = role_slot(target, heading, ActorKind::Firm, MarketRole::Buyer);
        assert!(firm_buyer.x > 0.0);
        let gov = role_slot(target, heading, ActorKind::Government, MarketRole::Buyer);
        assert!(gov.y.abs() > 0.0, "government rides a flank");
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
