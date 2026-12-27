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

/// How far buyers sit ahead of, and sellers behind, the local target.
pub const ROLE_BIAS: f32 = 0.55;

/// Half-length of the stretch of the path one role group drafts along.
pub const DRAFT_HALF: f32 = 0.55;

/// Slowest forward (+X) speed a chart boid may have.
pub const MIN_FORWARD: f32 = 0.12;

/// # Role Slot
///
/// The point a boid of this kind and role gathers around: buyers ahead of
/// the target (+X), sellers behind (-X), with government, institutions,
/// and foreign nudged to the flanks.
pub fn role_slot(target: Vec3, heading: Vec3, kind: ActorKind, role: MarketRole) -> Vec3 {
    let heading = if heading.length_squared() < 1e-6 { Vec3::X } else { heading.normalize() };
    let side = Vec3::new(-heading.y, heading.x, 0.0);
    let flank = match kind {
        ActorKind::Government => 0.32,
        ActorKind::Institution => -0.32,
        ActorKind::Foreign => 0.0,
        _ => 0.0,
    };
    target + heading * ROLE_BIAS * role.front() + side * flank
}

/// # Forward Facing
///
/// The direction a chart boid is drawn facing: its velocity, but never
/// pointing backward. If the velocity's x is not positive, the facing
/// keeps the velocity's pitch and yaw magnitudes but points +X.
pub fn forward_facing(vel: Vec3) -> Vec3 {
    let v = if vel.length_squared() < 1e-8 { Vec3::X } else { vel };
    Vec3::new(v.x.abs().max(0.35), v.y.clamp(-0.6, 0.6), v.z.clamp(-0.6, 0.6)).normalize()
}

/// One chart boid's identity for steering.
#[derive(Clone, Copy, Debug)]
pub struct ChartBoid {
    pub pos: Vec3,
    pub vel: Vec3,
    pub flock: usize,
    pub kind: ActorKind,
    pub role: MarketRole,
}

/// # Step Chart Boids
///
/// Advances chart boids. targets are indexed by flock. Every boid cruises
/// left to right (+X): it drafts forward through its role slot, weaves
/// gently in y and z, separates from nearby boids, and is drawn back
/// toward its slot's height and depth. When a boid drafts past the front
/// of its slot's stretch it slips back to the rear of that stretch, still
/// facing and moving +X, so the flock stays around its anchor without any
/// boid turning around. Forward speed is kept positive.
pub fn step_chart_boids(boids: &mut [ChartBoid], targets: &[Vec3], _headings: &[Vec3], dt: f32) {
    let before = boids.to_vec();
    let max_speed = 2.2;
    for (i, boid) in boids.iter_mut().enumerate() {
        let mut sep = Vec3::ZERO;
        for (j, other) in before.iter().enumerate() {
            if i == j {
                continue;
            }
            let offset = boid.pos - other.pos;
            let dist = offset.length();
            if dist < 0.38 && dist > 1e-5 {
                sep += offset / (dist * dist);
            }
        }
        let mut accel = sep * 0.35;
        let target = targets.get(boid.flock).copied().unwrap_or(Vec3::ZERO);
        let slot = role_slot(target, Vec3::X, boid.kind, boid.role);
        // Cruise forward, faster than the slot's own small surge.
        let cruise = 0.75;
        accel.x += (cruise - boid.vel.x) * 2.0;
        // Keep station across the path: pull y and z toward the slot.
        accel.y += (slot.y - boid.pos.y) * 2.4 - boid.vel.y * 1.6;
        accel.z += (slot.z - boid.pos.z) * 2.4 - boid.vel.z * 1.6;
        boid.vel += accel * dt;
        boid.vel.x = boid.vel.x.max(MIN_FORWARD);
        let speed = boid.vel.length();
        if speed > max_speed {
            boid.vel *= max_speed / speed;
            boid.vel.x = boid.vel.x.max(MIN_FORWARD);
        }
        boid.pos += boid.vel * dt;
        // Draft past the front: slip back to the rear, still moving +X.
        let span = DRAFT_HALF * 2.0;
        while boid.pos.x > slot.x + DRAFT_HALF {
            boid.pos.x -= span;
        }
        if boid.pos.x < slot.x - DRAFT_HALF - 0.6 {
            boid.pos.x = slot.x - DRAFT_HALF;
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
    fn flocks_always_head_left_to_right() {
        for i in 0..200 {
            let t = i as f32 * 0.05;
            assert_eq!(roving_heading(t, i % 7), Vec3::X);
        }
    }

    #[test]
    fn forward_facing_never_points_backward() {
        for v in [Vec3::X, -Vec3::X, Vec3::new(-2.0, 0.5, -0.3), Vec3::new(0.0, -1.0, 0.0), Vec3::ZERO] {
            assert!(forward_facing(v).x > 0.0, "{v:?}");
        }
    }

    #[test]
    fn chart_boids_fly_left_to_right_with_buyers_ahead_of_sellers() {
        let mut boids = Vec::new();
        for flock in 0..3 {
            for k in 0..6 {
                let role = if k % 2 == 0 { MarketRole::Buyer } else { MarketRole::Seller };
                let kind = ActorKind::ALL[k % 5];
                let x = flock as f32 * 4.0 + (k as f32 - 3.0) * 0.2;
                boids.push(ChartBoid { pos: Vec3::new(x, (k as f32) * 0.1, 0.0), vel: Vec3::new(-1.0, 0.2, 0.0), flock, kind, role });
            }
        }
        let targets: Vec<Vec3> = (0..3).map(|f| Vec3::new(f as f32 * 4.0, 0.0, 0.0)).collect();
        let headings = vec![Vec3::X; 3];
        let mut forward_steps = 0;
        let mut total_steps = 0;
        let mut prev: Vec<f32> = boids.iter().map(|b| b.pos.x).collect();
        let mut buyer_ahead = 0;
        let mut samples = 0;
        for step in 0..900 {
            step_chart_boids(&mut boids, &targets, &headings, 1.0 / 60.0);
            for (b, p) in boids.iter().zip(prev.iter_mut()) {
                assert!(b.vel.x > 0.0, "boid velocity turned backward: {:?}", b.vel);
                assert!(forward_facing(b.vel).x > 0.0);
                let dx = b.pos.x - *p;
                // A backward jump is only the slip from the front to the rear.
                if dx >= 0.0 {
                    forward_steps += 1;
                } else {
                    assert!(dx < -DRAFT_HALF, "boid swam backward by {dx}");
                }
                total_steps += 1;
                *p = b.pos.x;
                let slot = role_slot(targets[b.flock], Vec3::X, b.kind, b.role);
                assert!((b.pos.x - slot.x).abs() < DRAFT_HALF + 0.7, "boid left its flock: {:?}", b.pos);
            }
            if step > 120 {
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
        assert!(forward_steps as f32 / total_steps as f32 > 0.95, "boids mostly advance: {forward_steps}/{total_steps}");
        assert!(buyer_ahead as f32 / samples as f32 > 0.9, "buyers ahead of sellers: {buyer_ahead}/{samples}");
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
