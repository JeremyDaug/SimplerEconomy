//! # Home Hex Geometry
//!
//! Layout of the Home Hex on the ground plane (x to the east, z to the
//! south, so north is -z), and hit-testing a ground point to a sector.
//!
//! The core is a point-up hexagon. Inside it, the market is a disc at the
//! center, and the rest splits into north (Government), east (Pops),
//! south (Player), and west (Firms) by angle. Outside the rim sit the
//! Harbor to the north, Agriculture to the east, and Extraction to the
//! west. Pure math, so the tests cover it without a window.

use bevy::prelude::Vec2;

use crate::sim_bridge::Sector;

/// Circumradius of the core hex, in world units.
pub const HEX_RADIUS: f32 = 10.0;
/// Radius of the market disc at the center.
pub const MARKET_RADIUS: f32 = 2.7;
/// How far past the rim the outer regions reach.
pub const OUTER_REACH: f32 = 7.5;

/// # Hex Vertices
///
/// The six corners of a point-up hexagon of radius r centered at the
/// origin, starting at the north corner and going clockwise seen from above.
pub fn hex_vertices(r: f32) -> [Vec2; 6] {
    let mut out = [Vec2::ZERO; 6];
    for (i, v) in out.iter_mut().enumerate() {
        // Point-up: first corner straight north (-z).
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::FRAC_PI_3;
        *v = Vec2::new(r * angle.cos(), r * angle.sin());
    }
    out
}

/// # Inside Hex
///
/// Whether ground point p lies inside the point-up hexagon of radius r.
pub fn inside_hex(p: Vec2, r: f32) -> bool {
    let v = hex_vertices(r);
    let mut sign = 0i32;
    for i in 0..6 {
        let a = v[i];
        let b = v[(i + 1) % 6];
        let cross = (b - a).perp_dot(p - a);
        let s = if cross > 1e-5 { 1 } else if cross < -1e-5 { -1 } else { 0 };
        if s != 0 {
            if sign == 0 {
                sign = s;
            } else if sign != s {
                return false;
            }
        }
    }
    true
}

/// # Sector At
///
/// The sector under ground point p, or None when p is off the board.
///
/// Inside the core hex: the market disc, else the quadrant the point's
/// angle falls in. Outside: a band of width [OUTER_REACH] past the rim,
/// split into north harbor, east agriculture, and west extraction. The
/// south outside band belongs to no sector.
pub fn sector_at(p: Vec2) -> Option<Sector> {
    if inside_hex(p, HEX_RADIUS) {
        if p.length() <= MARKET_RADIUS {
            return Some(Sector::Market);
        }
        // Angle measured from north, clockwise: 0 north, 90 east, 180 south, 270 west.
        let deg = p.x.atan2(-p.y).to_degrees().rem_euclid(360.0);
        return Some(if !(45.0..315.0).contains(&deg) {
            Sector::Government
        } else if deg < 135.0 {
            Sector::Pops
        } else if deg < 225.0 {
            Sector::Player
        } else {
            Sector::Firms
        });
    }
    if !inside_hex(p, HEX_RADIUS + OUTER_REACH) {
        return None;
    }
    let deg = p.x.atan2(-p.y).to_degrees().rem_euclid(360.0);
    if !(60.0..300.0).contains(&deg) {
        Some(Sector::Harbor)
    } else if (60.0..150.0).contains(&deg) {
        Some(Sector::Agriculture)
    } else if (210.0..300.0).contains(&deg) {
        Some(Sector::Extraction)
    } else {
        None
    }
}

/// # Sector Center
///
/// A ground point in the middle of the sector, used for labels, flow
/// paths, and the selection marker.
pub fn sector_center(sector: Sector) -> Vec2 {
    match sector {
        Sector::Government => Vec2::new(0.0, -5.6),
        Sector::Pops => Vec2::new(5.4, 0.6),
        Sector::Player => Vec2::new(0.0, 5.8),
        Sector::Firms => Vec2::new(-5.4, 0.6),
        Sector::Market => Vec2::ZERO,
        Sector::Harbor => Vec2::new(0.0, -13.2),
        Sector::Agriculture => Vec2::new(12.6, 1.2),
        Sector::Extraction => Vec2::new(-12.6, 1.2),
    }
}

/// # Flow Paths
///
/// Sector pairs joined by the smoothed flow beads.
pub const FLOW_PATHS: [(Sector, Sector); 7] = [
    (Sector::Agriculture, Sector::Market),
    (Sector::Extraction, Sector::Firms),
    (Sector::Firms, Sector::Market),
    (Sector::Pops, Sector::Market),
    (Sector::Market, Sector::Harbor),
    (Sector::Government, Sector::Market),
    (Sector::Player, Sector::Market),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_point_up() {
        let v = hex_vertices(HEX_RADIUS);
        assert!(v[0].y < -9.9 && v[0].x.abs() < 1e-4, "first corner is north: {:?}", v[0]);
        assert!(inside_hex(Vec2::new(0.0, -9.5), HEX_RADIUS));
        // A flat-top hex would not reach that far north at x = 0... it would, same.
        // The east corner of a point-up hex is a flat edge, so x = 9.5 is outside.
        assert!(!inside_hex(Vec2::new(9.5, 0.0), HEX_RADIUS));
        assert!(inside_hex(Vec2::new(8.0, 0.0), HEX_RADIUS));
    }

    #[test]
    fn core_sectors_hit_their_regions() {
        assert_eq!(sector_at(Vec2::ZERO), Some(Sector::Market));
        assert_eq!(sector_at(Vec2::new(0.5, 1.0)), Some(Sector::Market));
        assert_eq!(sector_at(Vec2::new(0.0, -6.0)), Some(Sector::Government));
        assert_eq!(sector_at(Vec2::new(5.5, 0.0)), Some(Sector::Pops));
        assert_eq!(sector_at(Vec2::new(0.0, 6.0)), Some(Sector::Player));
        assert_eq!(sector_at(Vec2::new(-5.5, 0.0)), Some(Sector::Firms));
    }

    #[test]
    fn outer_sectors_sit_beside_their_neighbours() {
        assert_eq!(sector_at(Vec2::new(0.0, -13.0)), Some(Sector::Harbor));
        assert_eq!(sector_at(Vec2::new(12.5, 0.5)), Some(Sector::Agriculture));
        assert_eq!(sector_at(Vec2::new(-12.5, 0.5)), Some(Sector::Extraction));
        // South outside the rim is empty board.
        assert_eq!(sector_at(Vec2::new(0.0, 13.0)), None);
        // Far away is nothing.
        assert_eq!(sector_at(Vec2::new(40.0, 40.0)), None);
    }

    #[test]
    fn sector_centers_hit_their_own_sector() {
        for sector in Sector::ALL {
            assert_eq!(sector_at(sector_center(sector)), Some(sector), "{}", sector.name());
        }
    }
}
