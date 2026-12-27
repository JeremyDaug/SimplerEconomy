//! # Lens UI
//!
//! Pointer hover and click on the living market chart, plus flock labels,
//! axis tick labels, and the hover tooltip.

use bevy::prelude::*;
use bevy::picking::hover::HoverMap;

use crate::boids::{CHART_HALF_H, CHART_HALF_W};
use crate::lens::{self, Flock, GoodTooltip, HoveredGood, LensState, SelectedGood, LENS_ORIGIN};
use crate::sim_bridge::{GoodQuote, SimSnapshot, ROLLING_WINDOW_DAYS};
use crate::{MainCamera, UiText, View};

/// Formats a multi-day percent trend.
fn x_or(x: f32, shift: f32) -> f32 {
    x - shift
}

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

fn flock_points(lens_state: &LensState) -> Vec<(usize, Vec2)> {
    (0..lens_state.flocks.len())
        .filter(|&s| lens_state.flocks[s].listed)
        .map(|s| {
            let t = lens_state.local_target(s);
            (lens_state.flocks[s].good, Vec2::new(t.x, t.y))
        })
        .collect()
}

/// # Lens Pointer
///
/// Hovers the flock under the cursor and selects it on click. Clicking
/// empty space clears the selection.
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
) {
    if *view != View::MarketLens || blend.0 < 0.99 {
        if hovered_good.0.is_some() {
            hovered_good.0 = None;
        }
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
            .and_then(|p| lens::flock_at(p, &flock_points(&lens_state), lens::HIT_RADIUS))
    };
    if hovered_good.0 != hit_good {
        hovered_good.0 = hit_good;
    }
    if buttons.just_pressed(MouseButton::Left) && !over_ui && selected_good.0 != hit_good {
        selected_good.0 = hit_good;
    }
}

fn listed(lens_state: &LensState) -> Vec<(usize, &Flock)> {
    lens_state.flocks.iter().enumerate().filter(|(_, f)| f.listed).collect()
}

pub fn quote_of(snapshot: &SimSnapshot, good: usize) -> Option<&GoodQuote> {
    snapshot.top_goods.iter().find(|q| q.good == good)
}

/// # Refresh Lens UI
///
/// Updates flock labels, axis tick labels, and the hover tooltip.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh_lens_ui(
    snapshot: Res<SimSnapshot>,
    lens_state: Res<LensState>,
    hovered_good: Res<HoveredGood>,
    blend: Res<crate::CameraBlend>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    mut texts: Query<(&UiText, &mut Text)>,
    mut tooltip: Query<(&mut Node, &mut Visibility), (With<GoodTooltip>, Without<UiText>)>,
    mut labels: Query<(&UiText, &mut Node, &mut Visibility), Without<GoodTooltip>>,
) {
    let lens_on = blend.0 > 0.5;
    let listed = listed(&lens_state);
    let axes = lens_state.axes;

    for (kind, mut t) in texts.iter_mut() {
        let s = match kind {
            UiText::FlockLabel(slot) => match listed.get(*slot) {
                Some((_, f)) => match quote_of(&snapshot, f.good) {
                    Some(q) => q.name.clone(),
                    None => f.name.clone(),
                },
                None => String::new(),
            },
            UiText::AxisTickX(i) => {
                let lv = axes.x_lo + (axes.x_hi - axes.x_lo) * *i as f64 / 4.0;
                format!("{:.3}", lv.exp())
            }
            UiText::AxisTickY(i) => {
                let lv = axes.y_lo + (axes.y_hi - axes.y_lo) * *i as f64 / 4.0;
                format!("{:.3}", lv.exp())
            }
            UiText::AxisTitleX => "log rolling production (volume if none made)  →".to_string(),
            UiText::AxisTitleY => "↑ log rolling price".to_string(),
            UiText::GoodTooltip => match hovered_good.0.and_then(|g| quote_of(&snapshot, g)) {
                Some(q) => format!(
                    "{}\nRolling price ({ROLLING_WINDOW_DAYS}d): {:.3}\nMulti-day trend: {}\nRolling volume: {:.1}\nBuyers: {}   Sellers: {}",
                    q.name,
                    q.rolling_price,
                    trend_text(q.trend_pct),
                    q.rolling_volume,
                    q.buyers(),
                    q.sellers(),
                ),
                None => String::new(),
            },
            _ => continue,
        };
        if t.0 != s {
            t.0 = s;
        }
    }

    let cursor = windows.single().ok().and_then(|w| w.cursor_position());
    for (mut node, mut vis) in tooltip.iter_mut() {
        let show = lens_on && hovered_good.0.and_then(|g| quote_of(&snapshot, g)).is_some();
        *vis = if show { Visibility::Inherited } else { Visibility::Hidden };
        if let (true, Some(c)) = (show, cursor) {
            node.left = px(c.x + 18.0);
            node.top = px(c.y + 18.0);
        }
    }

    let cam = cameras.single().ok();
    // Flock labels: place each near its flock, nudging upward until it no
    // longer overlaps a label already placed, so dense charts stay readable.
    let mut placed_boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut flock_place: std::collections::HashMap<usize, Option<(f32, f32)>> = std::collections::HashMap::new();
    if lens_on {
        if let Some((camera, cam_tf)) = cam {
            for (slot, (s, f)) in listed.iter().enumerate() {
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
    for (kind, mut node, mut vis) in labels.iter_mut() {
        if let UiText::FlockLabel(slot) = kind {
            match flock_place.get(slot).copied().flatten() {
                Some((x, y)) if lens_on => {
                    node.left = px(x);
                    node.top = px(y);
                    *vis = Visibility::Inherited;
                }
                _ => *vis = Visibility::Hidden,
            }
            continue;
        }
        let world = match kind {
            UiText::AxisTickX(i) => {
                let x = -CHART_HALF_W + CHART_HALF_W * 2.0 * *i as f32 / 4.0;
                Some(LENS_ORIGIN + Vec3::new(x, -CHART_HALF_H - 0.9, 0.0))
            }
            UiText::AxisTickY(i) => {
                let y = -CHART_HALF_H + CHART_HALF_H * 2.0 * *i as f32 / 4.0;
                Some(LENS_ORIGIN + Vec3::new(-CHART_HALF_W - 0.9, y, 0.0))
            }
            UiText::AxisTitleX => Some(LENS_ORIGIN + Vec3::new(0.0, -CHART_HALF_H - 1.8, 0.0)),
            UiText::AxisTitleY => Some(LENS_ORIGIN + Vec3::new(-CHART_HALF_W - 2.2, CHART_HALF_H + 0.6, 0.0)),
            _ => continue,
        };
        let mut placed = false;
        if lens_on {
            if let (Some(world), Some((camera, cam_tf))) = (world, cam) {
                if let Ok(p) = camera.world_to_viewport(cam_tf, world) {
                    let shift = match kind {
                        UiText::AxisTickY(_) | UiText::AxisTitleY => 40.0,
                        _ => 16.0,
                    };
                    node.left = px(x_or(p.x, shift));
                    node.top = px(p.y - 8.0);
                    placed = true;
                }
            }
        }
        *vis = if placed { Visibility::Inherited } else { Visibility::Hidden };
    }
}
