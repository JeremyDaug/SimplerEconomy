//! # Lens UI
//!
//! Pointer hover and click in the Market Lens, plus the legend, ring
//! labels, hover tooltip, and selected-good detail card.

use bevy::prelude::*;
use bevy::picking::hover::HoverMap;

use crate::lens::{self, Flock, GoodPanel, GoodTooltip, LegendRow, LegendSwatch, LensState, SelectedGood, HoveredGood, LENS_ORIGIN};
use crate::palette::{hex, CREAM, INK, PAPER_SHADE};
use crate::sim_bridge::{GoodQuote, SimSnapshot, ROLLING_WINDOW_DAYS};
use crate::{MainCamera, UiText, View};

/// Formats a signed trend with a direction word.
fn trend_word(trend: f64) -> String {
    if trend > 1e-6 {
        format!("up +{trend:.3}")
    } else if trend < -1e-6 {
        format!("down {trend:.3}")
    } else {
        "=".into()
    }
}

/// # Cursor On Lens
///
/// Casts the cursor ray onto the lens floor plane and returns the hit
/// point relative to the lens center, in the xz plane.
pub fn cursor_on_lens(camera: &Camera, cam_tf: &GlobalTransform, cursor: Vec2) -> Option<Vec2> {
    let ray = camera.viewport_to_world(cam_tf, cursor).ok()?;
    let dir = ray.direction.as_vec3();
    if dir.y.abs() < 1e-5 {
        return None;
    }
    let t = (LENS_ORIGIN.y - ray.origin.y) / dir.y;
    if t < 0.0 {
        return None;
    }
    let hit = ray.origin + dir * t;
    Some(Vec2::new(hit.x - LENS_ORIGIN.x, hit.z - LENS_ORIGIN.z))
}

/// # Lens Pointer
///
/// In the Market Lens, hovers the ring under the cursor (or the legend row
/// under the pointer) and selects the good on a click. Clicking empty
/// space clears the selection.
#[allow(clippy::too_many_arguments)]
pub fn lens_pointer(
    buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    hover: Res<HoverMap>,
    nodes: Query<(), With<Node>>,
    rows: Query<&LegendRow>,
    parents: Query<&ChildOf>,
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
    let rings = lens_state.rings();
    let mut row_good = None;
    let mut over_ui = false;
    for hits in hover.values() {
        for e in hits.keys() {
            if nodes.get(*e).is_ok() {
                over_ui = true;
            }
            let mut entity = *e;
            loop {
                if let Ok(row) = rows.get(entity) {
                    row_good = lens_state.flocks.get(row.0).filter(|f| f.listed).map(|f| f.good);
                    break;
                }
                match parents.get(entity) {
                    Ok(p) => entity = p.parent(),
                    Err(_) => break,
                }
            }
        }
    }
    let ring_good = if over_ui {
        None
    } else {
        let (Ok(window), Ok((camera, cam_tf))) = (windows.single(), cameras.single()) else { return };
        window
            .cursor_position()
            .and_then(|c| cursor_on_lens(camera, cam_tf, c))
            .and_then(|p| lens::ring_at(p, &rings, lens::RING_BAND))
    };
    let hover_good = row_good.or(ring_good);
    if hovered_good.0 != hover_good {
        hovered_good.0 = hover_good;
    }
    if buttons.just_pressed(MouseButton::Left) && !over_ui && selected_good.0 != ring_good {
        selected_good.0 = ring_good;
    }
}

fn listed(lens_state: &LensState) -> Vec<&Flock> {
    lens_state.flocks.iter().filter(|f| f.listed).collect()
}

fn quote_of(snapshot: &SimSnapshot, good: usize) -> Option<&GoodQuote> {
    snapshot.top_goods.iter().find(|q| q.good == good)
}

/// # Refresh Lens UI
///
/// Updates the lens legend, ring labels, hover tooltip, and detail card.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh_lens_ui(
    snapshot: Res<SimSnapshot>,
    lens_state: Res<LensState>,
    selected_good: Res<SelectedGood>,
    hovered_good: Res<HoveredGood>,
    blend: Res<crate::CameraBlend>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    mut texts: Query<(&UiText, &mut Text)>,
    mut rows: Query<(&LegendRow, &mut Node, &mut BackgroundColor, &mut BorderColor), (Without<GoodTooltip>, Without<LegendSwatch>)>,
    mut swatches: Query<(&LegendSwatch, &mut BackgroundColor), (Without<LegendRow>, Without<GoodTooltip>)>,
    mut panel: Query<&mut Node, (With<GoodPanel>, Without<LegendRow>, Without<GoodTooltip>)>,
    mut tooltip: Query<(&mut Node, &mut Visibility), (With<GoodTooltip>, Without<LegendRow>, Without<GoodPanel>)>,
    mut labels: Query<(&UiText, &mut Node, &mut Visibility), (Without<GoodTooltip>, Without<LegendRow>, Without<GoodPanel>)>,
) {
    let lens_on = blend.0 > 0.5;
    let listed = listed(&lens_state);

    for (kind, mut t) in texts.iter_mut() {
        let s = match kind {
            UiText::LensLegend => format!(
                "Market Lens - how to read it\nEach ring = one traded good, innermost first by rolling volume.\nBoids on a ring = its rolling traded volume ({ROLLING_WINDOW_DAYS}-day average).\nColor = the good's own color, kept as ranks change.\nLabels: good, rolling volume / rolling price.\nHover a ring or row for a summary; click to inspect."
            ),
            UiText::LegendRow(slot) => match listed.get(*slot) {
                Some(f) => {
                    let mark = if selected_good.0 == Some(f.good) { "> " } else { "" };
                    match quote_of(&snapshot, f.good) {
                        Some(q) => format!(
                            "{mark}{}. {}   vol {:.0}   price {:.2}   {}",
                            slot + 1,
                            q.name,
                            q.rolling_volume,
                            q.rolling_price,
                            trend_word(q.rolling_trend)
                        ),
                        None => format!("{mark}{}. {}", slot + 1, f.name),
                    }
                }
                None => String::new(),
            },
            UiText::RingLabel(slot) => match listed.get(*slot) {
                Some(f) => match quote_of(&snapshot, f.good) {
                    Some(q) => format!("{}  vol {:.0}  {:.2}", q.name, q.rolling_volume, q.rolling_price),
                    None => f.name.clone(),
                },
                None => String::new(),
            },
            UiText::GoodDetail => match selected_good.0.and_then(|g| quote_of(&snapshot, g)) {
                Some(q) => format!(
                    "{}\n\nSpot price: {:.3} {}\nRolling avg price ({ROLLING_WINDOW_DAYS}d): {:.3}\nTrend: {}\nDay change: {:+.3}\nMarket trend (smoothed): {:+.2}% a day\n\nRolling volume ({ROLLING_WINDOW_DAYS}d): {:.1}\nSpot volume today: {:.1}\nMarket share: {:.1}%\n\nOffered today: {:.1}\nSought today: {:.1}\nWanted (incl. unfunded): {:.1}\nProduction today: {:.1}\nConsumption today: {:.1}\nStock: {:.1}\nMaker firms: {}",
                    q.name,
                    q.price,
                    snapshot.currency_name,
                    q.rolling_price,
                    trend_word(q.rolling_trend),
                    q.change,
                    q.price_trend * 100.0,
                    q.rolling_volume,
                    q.volume,
                    q.market_share,
                    q.offered,
                    q.sought,
                    q.wanted,
                    q.production,
                    q.consumption,
                    q.stock,
                    q.makers,
                ),
                None => String::new(),
            },
            UiText::GoodTooltip => match hovered_good.0.and_then(|g| quote_of(&snapshot, g)) {
                Some(q) => format!(
                    "{}\nRolling price {:.2}   volume {:.0}\nTrend: {}",
                    q.name,
                    q.rolling_price,
                    q.rolling_volume,
                    trend_word(q.rolling_trend)
                ),
                None => String::new(),
            },
            _ => continue,
        };
        if t.0 != s {
            t.0 = s;
        }
    }

    for (row, mut node, mut bg, mut border) in rows.iter_mut() {
        let flock = listed.get(row.0);
        node.display = if flock.is_some() { Display::Flex } else { Display::None };
        let selected = flock.is_some_and(|f| selected_good.0 == Some(f.good));
        let hovered = flock.is_some_and(|f| hovered_good.0 == Some(f.good));
        *bg = BackgroundColor(hex(if selected { PAPER_SHADE } else { CREAM }));
        *border = BorderColor::all(hex(if selected || hovered { INK } else { PAPER_SHADE }));
    }
    for (swatch, mut bg) in swatches.iter_mut() {
        if let Some(f) = listed.get(swatch.0) {
            *bg = BackgroundColor(hex(f.color));
        }
    }
    for mut node in panel.iter_mut() {
        node.display = if lens_on && selected_good.0.and_then(|g| quote_of(&snapshot, g)).is_some() {
            Display::Flex
        } else {
            Display::None
        };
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

    // Ring labels: just outside each ring on the side facing screen right.
    let cam = cameras.single().ok();
    for (kind, mut node, mut vis) in labels.iter_mut() {
        let UiText::RingLabel(slot) = kind else { continue };
        let mut placed = false;
        if lens_on {
            if let (Some(f), Some((camera, cam_tf))) = (listed.get(*slot), cam) {
                let right = cam_tf.right().as_vec3();
                let mut dir = Vec3::new(right.x, 0.0, right.z).normalize_or_zero();
                if dir == Vec3::ZERO {
                    dir = Vec3::X;
                }
                // Stagger neighboring labels so they do not stack.
                // Fan labels around the right half and the far side so neighbors do not overlap.
                const ANGLES: [f32; 8] = [0.0, -0.55, 0.55, -1.1, 1.1, -1.7, 1.7, 3.14];
                dir = Quat::from_rotation_y(ANGLES[*slot % 8]) * dir;
                let world = LENS_ORIGIN + dir * (f.radius + 0.3) + Vec3::new(0.0, -0.6, 0.0);
                if let Ok(p) = camera.world_to_viewport(cam_tf, world) {
                    node.left = px(p.x + 4.0);
                    node.top = px(p.y - 8.0);
                    placed = true;
                }
            }
        }
        *vis = if placed { Visibility::Inherited } else { Visibility::Hidden };
    }
}
