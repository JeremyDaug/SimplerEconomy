//! # Lens UI
//!
//! Pointer hover and click on the living market chart, plus flock labels
//! and the hover tooltip. The chart draws no axis ticks or titles.

use bevy::prelude::*;
use bevy::picking::hover::HoverMap;

use crate::lens::{self, Flock, GoodTooltip, HiddenGoods, HoveredGood, LensState, SelectedGood, LENS_ORIGIN};
use crate::sim_bridge::{GoodQuote, SimSnapshot, ROLLING_WINDOW_DAYS};
use crate::{MainCamera, UiText, View};

/// Offset from a flock's leading point to the middle of its streamer.
const STREAMER_CENTER: Vec3 = Vec3::new(-1.0, 0.0, 0.0);

/// Formats a multi-day percent trend.

pub fn trend_text(pct: f64) -> String {
    if pct > 0.05 {
        format!("^ +{pct:.1}%")
    } else if pct < -0.05 {
        format!("v {pct:.1}%")
    } else {
        "= 0.0%".into()
    }
}

/// # Cursor On Chart
///
/// Casts the cursor ray onto the chart plane (z = lens origin) and returns
/// the hit point relative to the lens center, in the xy plane.
pub fn cursor_on_chart(camera: &Camera, cam_tf: &GlobalTransform, cursor: Vec2) -> Option<Vec2> {
    let ray = camera.viewport_to_world(cam_tf, cursor).ok()?;
    let dir = ray.direction.as_vec3();
    if dir.z.abs() < 1e-5 {
        return None;
    }
    let t = (LENS_ORIGIN.z - ray.origin.z) / dir.z;
    if t < 0.0 {
        return None;
    }
    let hit = ray.origin + dir * t;
    Some(Vec2::new(hit.x - LENS_ORIGIN.x, hit.y - LENS_ORIGIN.y))
}

/// Hit radius (chart world units) when checking directly over live boids.
pub const BOID_HIT_RADIUS: f32 = 0.95;

fn flock_points(lens_state: &LensState) -> Vec<(usize, Vec2)> {
    (0..lens_state.flocks.len())
        .filter(|&s| lens_state.flocks[s].listed)
        .map(|s| {
            let t = lens_state.local_target(s) + STREAMER_CENTER;
            (lens_state.flocks[s].good, Vec2::new(t.x, t.y))
        })
        .collect()
}

/// # Good At Cursor
///
/// Picks the good under chart point `point`, prioritizing the good whose
/// live boids the cursor is directly over before falling back to the
/// nearest flock streamer center.
pub fn good_at_cursor(point: Vec2, lens_state: &LensState) -> Option<usize> {
    let mut best_boid: Option<(usize, f32)> = None;
    let r2 = BOID_HIT_RADIUS * BOID_HIT_RADIUS;
    for b in &lens_state.boids {
        let Some(flock) = lens_state.flocks.get(b.flock) else { continue };
        if !flock.listed {
            continue;
        }
        let d2 = (Vec2::new(b.pos.x, b.pos.y) - point).length_squared();
        if d2 <= r2 && best_boid.is_none_or(|(_, best)| d2 < best) {
            best_boid = Some((flock.good, d2));
        }
    }
    if let Some((good, _)) = best_boid {
        return Some(good);
    }
    lens::flock_at(point, &flock_points(lens_state), lens::HIT_RADIUS)
}

/// Pointer travel (logical px) under which a right press and release
/// counts as a right-click rather than a right-drag pan.
pub const RIGHT_CLICK_SLOP: f32 = 5.0;

/// # Right Click Is Hide
///
/// Whether a right press at `press` released at `release` is a click (not
/// a pan drag).
pub fn is_right_click(press: Vec2, release: Vec2) -> bool {
    (release - press).length() <= RIGHT_CLICK_SLOP
}

/// # Lens Pointer
///
/// Hovers the flock under the cursor and selects it on click. Clicking
/// empty space clears the selection. A right-click (press and release
/// without dragging, since right-drag pans the chart) on a flock hides
/// that good.
#[allow(clippy::too_many_arguments)]
pub fn lens_pointer(
    buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    hover: Res<HoverMap>,
    nodes: Query<(), With<Node>>,
    blend: Res<crate::CameraBlend>,
    view: Res<View>,
    lens_state: Res<LensState>,
    mut hovered_good: ResMut<HoveredGood>,
    mut selected_good: ResMut<SelectedGood>,
    mut hidden: ResMut<HiddenGoods>,
    mut right_press: Local<Option<(Vec2, Option<usize>)>>,
    time: Res<Time>,
    mut clicks: ResMut<crate::frame::GoodLeftClicks>,
    mut expanded: ResMut<crate::good_details::ExpandedDetails>,
    mut bridge: ResMut<crate::sim_bridge::ThreadedSim>,
) {
    if *view != View::MarketLens || blend.0 < 0.99 {
        if hovered_good.0.is_some() {
            hovered_good.0 = None;
        }
        *right_press = None;
        return;
    }
    let over_ui = hover.values().any(|hits| hits.keys().any(|e| nodes.get(*e).is_ok()));
    let hit_good = if over_ui {
        None
    } else {
        let (Ok(window), Ok((camera, cam_tf))) = (windows.single(), cameras.single()) else { return };
        window
            .cursor_position()
            .and_then(|c| cursor_on_chart(camera, cam_tf, c))
            .and_then(|p| good_at_cursor(p, &lens_state))
    };
    if hovered_good.0 != hit_good {
        hovered_good.0 = hit_good;
    }
    if buttons.just_pressed(MouseButton::Left) && !over_ui {
        // First click selects the flock's good; a second click on the same
        // good within the double-click window opens Expanded Good Details.
        match hit_good {
            Some(good) => {
                if clicks.click(good, time.elapsed_secs_f64()) {
                    expanded.from_lens = true;
                    expanded.good = Some(good);
                    bridge.send(crate::sim_bridge::SimCommand::InspectGood(Some(good)));
                }
            }
            None => clicks.reset(),
        }
        if selected_good.0 != hit_good {
            selected_good.0 = hit_good;
        }
    }
    let cursor = windows.single().ok().and_then(|w| w.cursor_position());
    if buttons.just_pressed(MouseButton::Right) {
        *right_press = if over_ui { None } else { cursor.map(|c| (c, hit_good)) };
    }
    if buttons.just_released(MouseButton::Right)
        && let Some((press, pressed_good)) = right_press.take()
        && let (Some(release), Some(good)) = (cursor, pressed_good)
        && !over_ui
        && is_right_click(press, release)
        && hit_good == Some(good)
    {
        // Hide the flock; a selected good stays selected so its detail
        // bar (with the Show button) remains open.
        hidden.hide(good);
    }
}

fn listed(lens_state: &LensState) -> Vec<(usize, &Flock)> {
    lens_state.flocks.iter().enumerate().filter(|(_, f)| f.listed).collect()
}

pub fn quote_of(snapshot: &SimSnapshot, good: usize) -> Option<&GoodQuote> {
    snapshot
        .top_goods
        .iter()
        .chain(snapshot.auction_goods.iter())
        .find(|q| q.good == good)
}

/// Whether a flock label for `good` should be visible: always when
/// `labels_on` is true, or when `good` is the currently selected good.
pub fn should_show_flock_label(good: usize, selected: Option<usize>, labels_on: bool) -> bool {
    labels_on || selected == Some(good)
}

/// # Refresh Lens UI
///
/// Updates flock labels and the hover tooltip.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh_lens_ui(
    snapshot: Res<SimSnapshot>,
    lens_state: Res<LensState>,
    hovered_good: Res<HoveredGood>,
    selected_good: Res<SelectedGood>,
    labels_on: Res<lens::LensLabelsOn>,
    blend: Res<crate::CameraBlend>,
    mode: Res<State<crate::AppMode>>,
    view: Res<crate::View>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    mut texts: Query<(&UiText, &mut Text)>,
    mut tooltip: Query<(&mut Node, &mut UiTransform, &mut Visibility), (With<GoodTooltip>, Without<UiText>)>,
    mut labels: Query<(&UiText, &mut UiTransform, &mut Visibility), Without<GoodTooltip>>,
) {
    let lens_on = blend.0 > 0.5;
    let tooltip_allowed = *mode.get() == crate::AppMode::Playing && *view == crate::View::MarketLens && lens_on;
    let listed = listed(&lens_state);

    for (kind, mut t) in texts.iter_mut() {
        let s = match kind {
            UiText::FlockLabel(slot) => match listed.get(*slot) {
                Some((_, f)) => match quote_of(&snapshot, f.good) {
                    Some(q) => q.name.clone(),
                    None => f.name.clone(),
                },
                None => String::new(),
            },
            UiText::GoodTooltip => match hovered_good.0.and_then(|g| quote_of(&snapshot, g)) {
                Some(q) => format!(
                    "{}\nRolling price ({ROLLING_WINDOW_DAYS}d): {:.3}\nMulti-day trend: {}\nRolling volume: {:.1}\nBuyers: {}   Sellers: {}",
                    q.name,
                    q.rolling_price,
                    trend_text(q.trend_pct),
                    q.rolling_volume,
                    q.buyers(),
                    q.sellers(),
                ) + "\nRight-click: hide",
                None => String::new(),
            },
            _ => continue,
        };
        if t.0 != s {
            t.0 = s;
        }
    }

    let cursor = windows.single().ok().and_then(|w| w.cursor_position());
    for (mut node, mut tf, mut vis) in tooltip.iter_mut() {
        // Sole owner of the tooltip's visibility: hide it completely (no
        // layout, no paint) unless a hovered good has a quote to show.
        let show = tooltip_allowed && hovered_good.0.and_then(|g| quote_of(&snapshot, g)).is_some();
        let want_display = if show { Display::Flex } else { Display::None };
        if node.display != want_display {
            node.display = want_display;
        }
        let want_vis = if show { Visibility::Inherited } else { Visibility::Hidden };
        if *vis != want_vis {
            *vis = want_vis;
        }
        if let (true, Some(c)) = (show, cursor) {
            crate::move_label(&mut tf, c.x + 18.0, c.y + 18.0);
        }
    }

    let cam = cameras.single().ok();
    // Flock labels: place each near its flock, nudging upward until it no
    // longer overlaps a label already placed, so dense charts stay readable.
    let mut placed_boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut flock_place: std::collections::HashMap<usize, Option<(f32, f32)>> = std::collections::HashMap::new();
    if lens_on && (labels_on.0 || selected_good.0.is_some()) {
        if let Some((camera, cam_tf)) = cam {
            for (slot, (s, f)) in listed.iter().enumerate() {
                if !should_show_flock_label(f.good, selected_good.0, labels_on.0) {
                    continue;
                }
                let t = lens_state.local_target(*s);
                let world = LENS_ORIGIN + t + Vec3::new(0.0, 1.1, 0.0);
                let Ok(p) = camera.world_to_viewport(cam_tf, world) else { continue };
                let w = f.name.len() as f32 * 6.6 + 8.0;
                let h = 16.0;
                let mut x = p.x - w / 2.0;
                let mut y = p.y - h;
                let mut ok = false;
                for _ in 0..12 {
                    let hit = placed_boxes.iter().any(|&(bx, by, bw, bh)| x < bx + bw && x + w > bx && y < by + bh && y + h > by);
                    if !hit {
                        ok = true;
                        break;
                    }
                    y -= h + 1.0;
                }
                if !ok {
                    x += w * 0.6;
                }
                placed_boxes.push((x, y, w, h));
                flock_place.insert(slot, Some((x, y)));
            }
        }
    }
    for (kind, mut tf, mut vis) in labels.iter_mut() {
        if let UiText::FlockLabel(slot) = kind {
            match flock_place.get(slot).copied().flatten() {
                Some((x, y)) if lens_on && y >= crate::framing::CONTENT_TOP => {
                    crate::move_label(&mut tf, x, y);
                    if *vis != Visibility::Inherited {
                        *vis = Visibility::Inherited;
                    }
                }
                _ => {
                    if *vis != Visibility::Hidden {
                        *vis = Visibility::Hidden;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod right_click_tests {
    use super::*;

    #[test]
    fn right_click_is_distinguished_from_a_right_drag_pan() {
        assert!(is_right_click(Vec2::new(100.0, 100.0), Vec2::new(102.0, 101.0)));
        assert!(!is_right_click(Vec2::new(100.0, 100.0), Vec2::new(140.0, 100.0)), "a drag pans, it does not hide");
    }
}

#[cfg(test)]
mod cursor_priority_tests {
    use super::*;
    use crate::boids::{ActorKind, MarketRole};
    use crate::lens::{Boid, Flock, LensState};

    #[test]
    fn good_at_cursor_prioritizes_live_boid_under_mouse_over_closer_anchor() {
        let mut state = LensState::default();
        // Flock 0 (good 10) has its streamer target near (0, 0).
        // Flock 1 (good 20) has its streamer target far away at (8, 0),
        // but has a live boid right at (0.3, 0.0).
        state.flocks.push(Flock {
            good: 10,
            name: "Grain".into(),
            anchor: Vec3::new(1.0, 0.0, 0.0), // local_target + STREAMER_CENTER = (0, 0)
            target_anchor: Vec3::new(1.0, 0.0, 0.0),
            size: 1.0,
            target_size: 1.0,
            targets: [[0; 2]; 5],
            color: 0,
            listed: true,
            quote: None,
        });
        state.flocks.push(Flock {
            good: 20,
            name: "Iron".into(),
            anchor: Vec3::new(9.0, 0.0, 0.0),
            target_anchor: Vec3::new(9.0, 0.0, 0.0),
            size: 1.0,
            target_size: 1.0,
            targets: [[0; 2]; 5],
            color: 0,
            listed: true,
            quote: None,
        });
        state.boids.push(Boid {
            pos: Vec3::new(0.3, 0.0, 0.0),
            vel: Vec3::X,
            flock: 1,
            id: 1,
            scale: 1.0,
            retiring: false,
            kind: ActorKind::Firm,
            role: MarketRole::Seller,
        });
        // Cursor at (0.35, 0.0) is right on top of good 20's live boid,
        // even though good 10's streamer center is at (0, 0).
        assert_eq!(good_at_cursor(Vec2::new(0.35, 0.0), &state), Some(20));
        // Cursor near good 10's streamer center but far from good 20's boid falls back to good 10.
        assert_eq!(good_at_cursor(Vec2::new(-0.8, 0.0), &state), Some(10));
    }
}

#[cfg(test)]
mod lens_label_toggle_tests {
    use super::*;

    #[test]
    fn lens_labels_default_off_and_always_show_selected_good() {
        assert!(!lens::LensLabelsOn::default().0, "Market Lens labels start Off by default");
        // Off + nothing selected -> no labels.
        assert!(!should_show_flock_label(1, None, false));
        // Off + good 1 selected -> only good 1 labeled.
        assert!(should_show_flock_label(1, Some(1), false));
        assert!(!should_show_flock_label(2, Some(1), false));
        // On -> all goods labeled, including selected.
        assert!(should_show_flock_label(1, Some(1), true));
        assert!(should_show_flock_label(2, Some(1), true));
        assert!(should_show_flock_label(2, None, true));
    }
}
