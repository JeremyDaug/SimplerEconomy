//! # Market Boids
//!
//! The 3D flocking model behind the Market Lens. Each top traded good is
//! a flock; each unit of trade is a few boids. Boids steer by separation,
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
