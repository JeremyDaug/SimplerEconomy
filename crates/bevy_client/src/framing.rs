//! # Home Hex Framing
//!
//! Where the single orthographic camera looks, and how tall its view is,
//! while it shows the Home Hex. Pure math, so the tests cover it without a
//! window.
//!
//! The camera keeps a fixed tilt: it sits at look-at + [HEX_EYE_OFFSET].
//! Because the view is orthographic, only the look-at point and the
//! vertical view height change the framing.
//!
//! Vertical: the bottom point of the core hex lands just above the bottom
//! ticker (or a small margin above the bottom edge on the title screen),
//! and the north edge of Global Harbor lands just below the top bar (or a
//! small margin below the top edge). Those two constraints fix both the
//! view height and the look-at z.
//!
//! Horizontal: the hex center (world x = 0) lands at the midpoint of the
//! open space between the side panels. Moving the camera and look-at to
//! -X moves the hex to the right on screen, and +X moves it to the left.

use bevy::prelude::Vec3;

use crate::hex::HEX_RADIUS;

#[cfg(test)]
use crate::sim_bridge::Sector;

/// Camera position relative to its look-at point on the Home Hex.
pub const HEX_EYE_OFFSET: Vec3 = Vec3::new(0.0, 26.0, 24.0);

/// Height of the in-game top bar, in logical pixels.
pub const TOP_BAR_HEIGHT: f32 = 52.0;
/// Height of the dedicated navigation bar directly beneath the top bar.
pub const NAV_BAR_HEIGHT: f32 = 48.0;
/// Top of every in-game screen and side panel, below both bars.
pub const CONTENT_TOP: f32 = TOP_BAR_HEIGHT + NAV_BAR_HEIGHT;

/// Bottom point of the core hex (south corner), plus a small margin.
pub const SOUTH_POINT: Vec3 = Vec3::new(0.0, 0.0, HEX_RADIUS + 0.3);

/// North edge of the Global Harbor water, plus a small margin. The harbor
/// label sits just south of this.
pub const HARBOR_TOP: Vec3 = Vec3::new(0.0, 0.0, -16.9);

/// Gap between the navigation bar and the top of Global Harbor, in pixels.
pub const HUB_TOP_GAP: f32 = 12.0;
/// Gap between the bottom point of the hex and the bottom ticker, in pixels.
pub const HUB_BOTTOM_GAP: f32 = 10.0;
/// Title screen margins, in pixels, from the top and bottom screen edges.
pub const MENU_TOP_GAP: f32 = 30.0;
pub const MENU_BOTTOM_GAP: f32 = 30.0;
/// Gap kept between the title menu card and the board, in pixels.
pub const MENU_RIGHT_GAP: f32 = 24.0;

/// Left edge of the title menu card, in logical pixels.
pub const MENU_LEFT: f32 = 48.0;
/// Fallback title menu card width before layout has measured it.
pub const MENU_FALLBACK_WIDTH: f32 = 300.0;

/// Left detail bar: left offset plus width.
pub const DETAIL_BAR_RIGHT_EDGE: f32 = 12.0 + 380.0;

/// Screen-space camera axes for the fixed Home Hex tilt.
/// Returns (right, up).
pub fn hex_camera_axes() -> (Vec3, Vec3) {
    let forward = (-HEX_EYE_OFFSET).normalize();
    let right = forward.cross(Vec3::Y).normalize();
    let up = right.cross(forward).normalize();
    (right, up)
}

/// Pixel band (top, bottom) the composition should fill, in logical pixels.
pub fn vertical_band(window_height: f32, menu: bool, bottom_bar: f32) -> (f32, f32) {
    if menu {
        (MENU_TOP_GAP, window_height - MENU_BOTTOM_GAP)
    } else {
        (CONTENT_TOP + HUB_TOP_GAP, window_height - bottom_bar - HUB_BOTTOM_GAP)
    }
}

/// # Home Framing
///
/// View height and look-at point that frame the Home Hex composition in
/// the open space.
///
/// * `window`: logical window size.
/// * `band`: pixel rows (top, bottom) that the harbor top and hex bottom
///   should land on.
/// * `left_inset`, `right_inset`: logical pixels covered by side panels.
pub fn home_framing(window: (f32, f32), band: (f32, f32), left_inset: f32, right_inset: f32) -> (f32, Vec3) {
    let wh = window.1.max(1.0);
    let (_, up) = hex_camera_axes();
    let span_u = (HARBOR_TOP - SOUTH_POINT).dot(up);
    let pixel_span = (band.1 - band.0).max(1.0);
    let height = wh * span_u / pixel_span;

    // South point lands on band.1.
    // pixel_y = wh * (0.5 - u / height), so u = height * (0.5 - pixel_y / wh).
    let u_south = height * (0.5 - band.1 / wh);
    // (SOUTH_POINT - look) . up = u_south, look = (x, 0, z), up.x = 0.
    let look_dot_up = SOUTH_POINT.dot(up) - u_south;
    let look_z = if up.z.abs() > 1e-6 { look_dot_up / up.z } else { 0.0 };

    // Hex center x = 0 lands at the midpoint of [left_inset, ww - right_inset].
    // look_x = (right_inset - left_inset) / 2 * height / wh.
    let look_x = (right_inset - left_inset) * 0.5 * height / wh;
    (height, Vec3::new(look_x, 0.0, look_z))
}


/// East and west extents of the Home Hex composition, in world units.
pub const BOARD_EAST: f32 = 15.6;
pub const BOARD_WEST: f32 = -15.8;

/// East extent the title screen keeps inside the window. Smaller than
/// [BOARD_EAST] so the core hex can sit centered in the open space right
/// of the menu card; the outer part of Agriculture may clip at the right
/// edge, but its middle stays on screen.
pub const MENU_BOARD_EAST: f32 = 11.5;

/// Keep the outer regions inside the window when the open-space centering
/// would push one of them off the screen edge. Does not pull the board out
/// from under side panels when the board is wider than the open space.
pub fn keep_board_on_screen(look_x: f32, height: f32, window: (f32, f32), margin_px: f32) -> f32 {
    keep_board_on_screen_within(look_x, height, window, margin_px, BOARD_EAST)
}

/// Title-screen version of [keep_board_on_screen]: centering the core hex
/// wins over keeping all of Agriculture on screen, so only the softer
/// [MENU_BOARD_EAST] extent is held inside the right edge.
pub fn keep_menu_board_on_screen(look_x: f32, height: f32, window: (f32, f32), margin_px: f32) -> f32 {
    keep_board_on_screen_within(look_x, height, window, margin_px, MENU_BOARD_EAST)
}

fn keep_board_on_screen_within(look_x: f32, height: f32, window: (f32, f32), margin_px: f32, board_east: f32) -> f32 {
    let (ww, wh) = window;
    let s = wh.max(1.0) / height.max(0.1);
    // screen_x = ww/2 + (x - look_x) * s
    let min_look = board_east - (ww / 2.0 - margin_px) / s;
    let max_look = BOARD_WEST + (ww / 2.0 - margin_px) / s;
    if min_look > max_look {
        look_x
    } else {
        look_x.clamp(min_look, max_look)
    }
}
/// Projects a world point to logical pixels for a Home Hex framing.
pub fn project_home(point: Vec3, look: Vec3, height: f32, window: (f32, f32)) -> (f32, f32) {
    let (right, up) = hex_camera_axes();
    let (ww, wh) = window;
    let v = point - look;
    let aspect = ww / wh.max(1.0);
    let ndc_x = v.dot(right) / (height * 0.5 * aspect);
    let ndc_y = v.dot(up) / (height * 0.5);
    ((ndc_x + 1.0) * 0.5 * ww, (1.0 - ndc_y) * 0.5 * wh)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: (f32, f32) = (1600.0, 900.0);

    #[test]
    fn camera_axes_match_the_tilt() {
        let (right, up) = hex_camera_axes();
        assert!((right - Vec3::X).length() < 1e-5, "screen right is +X: {right:?}");
        assert!(up.y > 0.0 && up.z < 0.0, "screen up leans north: {up:?}");
    }

    #[test]
    fn start_menu_shifts_the_hex_right_into_the_open_space() {
        let menu_right = MENU_LEFT + MENU_FALLBACK_WIDTH;
        let left_inset = menu_right + MENU_RIGHT_GAP;
        let band = vertical_band(WIN.1, true, 48.0);
        let (h, look) = home_framing(WIN, band, left_inset, 0.0);
        assert!(look.x < 0.0, "camera moves left so the hex moves right: {}", look.x);
        let (px, _) = project_home(Vec3::ZERO, look, h, WIN);
        let mid = (left_inset + WIN.0) / 2.0;
        assert!((px - mid).abs() < 0.5, "hex center {px} should be at open midpoint {mid}");
        assert!(px > WIN.0 / 2.0);
    }

    #[test]
    fn hub_centers_between_side_panels() {
        let band = vertical_band(WIN.1, false, 48.0);
        let fav = crate::FAVORITES_WIDTH;

        // Left detail bar closed: only the right favorites bar covers space,
        // so the hex moves left (camera moves right, +X).
        let (h, look) = home_framing(WIN, band, 0.0, fav);
        assert!(look.x > 0.0, "closed left bar: camera moves right, hex moves left: {}", look.x);
        let (px, _) = project_home(Vec3::ZERO, look, h, WIN);
        let mid = (0.0 + WIN.0 - fav) / 2.0;
        assert!((px - mid).abs() < 0.5, "{px} vs {mid}");

        // Left detail bar open: insets are close, hex sits near screen center.
        let (h2, look2) = home_framing(WIN, band, DETAIL_BAR_RIGHT_EDGE, fav);
        let (px2, _) = project_home(Vec3::ZERO, look2, h2, WIN);
        let mid2 = (DETAIL_BAR_RIGHT_EDGE + WIN.0 - fav) / 2.0;
        assert!((px2 - mid2).abs() < 0.5, "{px2} vs {mid2}");
        assert!(look2.x < 0.0, "wider left panel pushes the hex right: {}", look2.x);
        assert!(px2 > px, "opening the left bar slides the hex right");
    }

    #[test]
    fn vertical_framing_lands_on_the_bars() {
        let bottom_bar = 48.0;
        let band = vertical_band(WIN.1, false, bottom_bar);
        let (h, look) = home_framing(WIN, band, 0.0, crate::FAVORITES_WIDTH);
        let (_, south_y) = project_home(SOUTH_POINT, look, h, WIN);
        let (_, north_y) = project_home(HARBOR_TOP, look, h, WIN);
        assert!((south_y - (WIN.1 - bottom_bar - HUB_BOTTOM_GAP)).abs() < 0.5, "south {south_y}");
        assert!((north_y - (CONTENT_TOP + HUB_TOP_GAP)).abs() < 0.5, "north {north_y}");
        assert!(h < 34.0, "framed view is closer than the old 34-unit view: {h}");

        let band_m = vertical_band(WIN.1, true, bottom_bar);
        let (hm, lookm) = home_framing(WIN, band_m, 370.0, 0.0);
        let (_, sy) = project_home(SOUTH_POINT, lookm, hm, WIN);
        let (_, ny) = project_home(HARBOR_TOP, lookm, hm, WIN);
        assert!((sy - (WIN.1 - MENU_BOTTOM_GAP)).abs() < 0.5, "menu south {sy}");
        assert!((ny - MENU_TOP_GAP).abs() < 0.5, "menu north {ny}");
    }

    #[test]
    fn framing_scales_with_window_size() {
        let win = (2560.0, 1440.0);
        let band = vertical_band(win.1, false, 48.0);
        let (h, look) = home_framing(win, band, DETAIL_BAR_RIGHT_EDGE, crate::FAVORITES_WIDTH);
        let (px, sy) = project_home(Vec3::ZERO, look, h, win);
        let (_, south_y) = project_home(SOUTH_POINT, look, h, win);
        let mid = (DETAIL_BAR_RIGHT_EDGE + win.0 - crate::FAVORITES_WIDTH) / 2.0;
        assert!((px - mid).abs() < 0.5);
        assert!((south_y - band.1).abs() < 0.5);
        let _ = sy;
    }

    #[test]
    fn menu_centers_the_core_hex_and_lets_agriculture_clip_a_little() {
        let menu_right = MENU_LEFT + 270.0;
        let left_inset = menu_right + MENU_RIGHT_GAP;
        let band = vertical_band(WIN.1, true, 48.0);
        let (h, look) = home_framing(WIN, band, left_inset, 0.0);
        let clamped = keep_menu_board_on_screen(look.x, h, WIN, 16.0);
        assert!((clamped - look.x).abs() < 1e-4, "menu keeps the centered shift: {clamped} vs {}", look.x);
        let look2 = Vec3::new(clamped, look.y, look.z);
        let (cx, _) = project_home(Vec3::ZERO, look2, h, WIN);
        let mid = (left_inset + WIN.0) / 2.0;
        assert!((cx - mid).abs() < 0.5, "core hex {cx} centered in open space {mid}");
        // Agriculture's middle stays on screen even if its outer edge clips.
        let agri = crate::hex::sector_center(Sector::Agriculture);
        let (ax, _) = project_home(Vec3::new(agri.x, 0.0, agri.y), look2, h, WIN);
        assert!(ax < WIN.0 - 16.0, "agriculture center {ax} stays on screen");
        let (east_px, _) = project_home(Vec3::new(BOARD_EAST, 0.0, 1.2), look2, h, WIN);
        let clip = (east_px - WIN.0).max(0.0);
        let (agri_west, _) = project_home(Vec3::new(8.66, 0.0, 1.2), look2, h, WIN);
        assert!(clip < 0.4 * (east_px - agri_west), "agriculture clips only a little: {clip} px");
        // The old hub clamp would have pulled the hex left of center.
        assert!(keep_board_on_screen(look.x, h, WIN, 16.0) > look.x);
    }

    #[test]
    fn menu_clamp_still_stops_agriculture_leaving_entirely() {
        let band = vertical_band(WIN.1, true, 48.0);
        let (h, look) = home_framing(WIN, band, 900.0, 0.0);
        let clamped = keep_menu_board_on_screen(look.x, h, WIN, 16.0);
        let look2 = Vec3::new(clamped, look.y, look.z);
        let (soft_east, _) = project_home(Vec3::new(MENU_BOARD_EAST, 0.0, 1.2), look2, h, WIN);
        assert!(soft_east <= WIN.0 - 16.0 + 0.5, "soft east extent {soft_east} stays inside");
    }
}
