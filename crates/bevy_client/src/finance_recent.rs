//! # Recent Bank Accounts
//!
//! Scrollable, sortable tables of one bank's recent loans and deposits,
//! shared by the Finance bank charts and the firm bank module screen.

use std::cmp::Ordering;

use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::finance::{clean, fmt_coin};
use crate::finance_bank_data::{RecentAccount, RecentBankAccounts, RECENT_DAYS, RECENT_LIMIT};
use crate::palette::{hex, CREAM, INK};

const MUTED: u32 = 0x5E5952;

/// Sorting and scrolling of the recent account tables.
/// Index 0 is loans, index 1 is deposits.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct RecentTableState {
    /// Column and descending flag of each table.
    pub sort: [(usize, bool); 2],
    /// Vertical scroll of [screen][table]; screen 0 is Finance, 1 the firm screen.
    pub scroll: [[f32; 2]; 2],
}

impl Default for RecentTableState {
    /// # Default
    ///
    /// Returns both tables sorted by day, newest first, scrolled to the top.
    fn default() -> Self {
        Self { sort: [(0, true), (0, true)], scroll: [[0.0; 2]; 2] }
    }
}

/// Header that sorts a recent table: table index and column.
#[derive(Component, Clone, Copy)]
pub struct RecentSort(pub usize, pub usize);

/// Scrollable body of a recent table: screen index and table index.
#[derive(Component, Clone, Copy)]
pub struct RecentScroll(pub usize, pub usize);

/// Container of the recent tables on the firm bank module screen.
#[derive(Component)]
pub struct FirmRecentTables;

/// Marks the firm screen's recent tables as those of its checking bank.
#[derive(Component)]
pub struct FirmCheckingRecentTables;

/// # Label
///
/// Returns a text bundle of [text], [size], and [color] that ignores picking.
fn label(text: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(text),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        bevy::picking::Pickable::IGNORE,
    )
}

/// # Sorted Accounts
///
/// Returns [rows] sorted by [col], descending when [desc]. Equal values
/// keep their original order.
pub fn sorted_accounts(rows: &[RecentAccount], loans: bool, col: usize, desc: bool) -> Vec<&RecentAccount> {
    let mut out: Vec<&RecentAccount> = rows.iter().collect();
    out.sort_by(|a, b| {
        let order = match col {
            0 => a.day.cmp(&b.day),
            1 => a.actor.to_lowercase().cmp(&b.actor.to_lowercase()),
            2 => a.amount.total_cmp(&b.amount),
            3 => a.rate.total_cmp(&b.rate),
            4 if loans => a.term_days.cmp(&b.term_days),
            4 => a.balance.total_cmp(&b.balance),
            _ => Ordering::Equal,
        };
        if desc { order.reverse() } else { order }
    });
    out
}

/// # Cell
///
/// Returns the layout node of column [col] in a recent account table.
fn cell(col: usize) -> Node {
    let grow = [45.0, 140.0, 75.0, 75.0, 70.0][col];
    Node {
        flex_grow: grow,
        flex_shrink: 1.0,
        flex_basis: px(0),
        min_width: if col == 0 { px(54) } else { px(0) },
        padding: UiRect::horizontal(px(4)),
        justify_content: if col >= 2 { JustifyContent::FlexEnd } else { JustifyContent::FlexStart },
        ..default()
    }
}

/// # Spawn Tables
///
/// Spawns the recent loans and recent deposits of one bank under [p],
/// side by side. [screen] is 0 for Finance and 1 for the firm screen.
pub fn spawn_tables(p: &mut ChildSpawnerCommands, name: &str, accounts: &RecentBankAccounts, sort: &RecentTableState, screen: usize) {
    p.spawn(label(
        format!(
            "Recent accounts of {name}: last {RECENT_DAYS} days, up to {RECENT_LIMIT} entries per table, initially newest first. Deposits show each depositor's net increase for the day. Click a column header to sort."
        ),
        12.0,
        MUTED,
    ));
    p.spawn(Node { width: Val::Percent(100.0), column_gap: px(10), flex_shrink: 0.0, ..default() })
        .with_children(|cols| {
            for table in 0..2 {
                let loans = table == 0;
                let rows = if loans { &accounts.loans } else { &accounts.deposits };
                let headers = if loans {
                    ["Day", "Borrower", "Principal", "Rate", "Term"]
                } else {
                    ["Day", "Depositor", "Deposited", "Rate", "Balance"]
                };
                let (sort_col, desc) = sort.sort[table];
                cols.spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        flex_basis: px(0),
                        min_width: px(0),
                        row_gap: px(3),
                        padding: UiRect::all(px(6)),
                        border: UiRect::all(px(1)),
                        ..default()
                    },
                    BorderColor::all(hex(INK)),
                ))
                .with_children(|c| {
                    let title = if loans { "Recent loans" } else { "Recent deposits" };
                    c.spawn(label(format!("{title} ({})", rows.len()), 15.0, INK));
                    c.spawn((
                        Node { width: Val::Percent(100.0), flex_shrink: 0.0, border: UiRect::bottom(px(1)), ..default() },
                        BorderColor::all(hex(INK)),
                    ))
                    .with_children(|hdr| {
                        for (i, title) in headers.iter().enumerate() {
                            let active = sort_col == i;
                            let mark = if active { if desc { " v" } else { " ^" } } else { "" };
                            hdr.spawn((Button, RecentSort(table, i), cell(i), BackgroundColor(hex(if active { 0xF1DFA8 } else { CREAM }))))
                                .with_child(label(format!("{title}{mark}"), 12.0, INK));
                        }
                    });
                    c.spawn((
                        RecentScroll(screen, table),
                        Node {
                            flex_direction: FlexDirection::Column,
                            width: Val::Percent(100.0),
                            max_height: px(220),
                            overflow: Overflow::scroll_y(),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        ScrollPosition(Vec2::new(0.0, sort.scroll[screen][table])),
                    ))
                    .with_children(|body| {
                        if rows.is_empty() {
                            let empty = if loans {
                                format!("No outstanding loans originated in the last {RECENT_DAYS} days.")
                            } else {
                                format!("No deposits recorded in the last {RECENT_DAYS} days.")
                            };
                            body.spawn(label(empty, 12.0, MUTED));
                        }
                        for (i, row) in sorted_accounts(rows, loans, sort_col, desc).into_iter().enumerate() {
                            let values = [
                                row.day.to_string(),
                                row.actor.clone(),
                                fmt_coin(row.amount),
                                format!("{:.2}%/day", clean(row.rate) * 100.0),
                                if loans { format!("{} days", row.term_days) } else { fmt_coin(row.balance) },
                            ];
                            body.spawn((
                                Node { width: Val::Percent(100.0), flex_shrink: 0.0, padding: UiRect::vertical(px(2)), ..default() },
                                BackgroundColor(hex(if i % 2 == 0 { CREAM } else { 0xEFE8D8 })),
                            ))
                            .with_children(|r| {
                                for (col, value) in values.into_iter().enumerate() {
                                    r.spawn((cell(col), bevy::picking::Pickable::IGNORE))
                                        .with_child((label(value, 12.0, INK), TextLayout::new(Justify::Left, LineBreak::WordBoundary)));
                                }
                            });
                        }
                    });
                });
            }
        });
}

/// # On Sort
///
/// Sorts the recent table whose header was pressed. Pressing the same
/// header reverses the order; a new text column sorts ascending and a new
/// numeric column descending.
pub fn on_sort(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&RecentSort>,
    mut press_guard: ResMut<crate::ButtonPressGuard>,
    frame: Res<bevy::diagnostic::FrameCount>,
    mut sort: ResMut<RecentTableState>,
) {
    if activate.button != bevy::picking::pointer::PointerButton::Primary
        || activate.original_event_target() != activate.entity
    {
        return;
    }
    let Ok(&RecentSort(table, col)) = actions.get(activate.entity) else { return };
    if !press_guard.accept(activate.pointer.id, frame.0) {
        return;
    }
    let current = sort.sort[table];
    sort.sort[table] = if current.0 == col { (col, !current.1) } else { (col, col != 1) };
    for screen in 0..2 {
        sort.scroll[screen][table] = 0.0;
    }
}

/// # Sync Firm Tables
///
/// Fills the firm bank module's recent table container when it appears or
/// when its bank data or sorting changes.
pub fn sync_firm_tables(
    mut commands: Commands,
    snapshot: Res<crate::sim_bridge::SimSnapshot>,
    firm: Res<crate::player_firm::PlayerFirmState>,
    sort: Res<RecentTableState>,
    containers: Query<(Entity, Has<RecentBuilt>, Has<FirmCheckingRecentTables>), With<FirmRecentTables>>,
    mut last: Local<Option<(usize, RecentBankAccounts, [(usize, bool); 2])>>,
) {
    if containers.is_empty() {
        *last = None;
        return;
    }
    let target = firm.target_firm(&snapshot);
    let Some(s) = snapshot.firm_screen.as_ref().filter(|s| Some(s.firm_id) == target) else { return };
    let checking = containers.iter().any(|(_, _, checking)| checking);
    let accounts = if checking { &s.recent_checking_accounts } else { &s.recent_bank_accounts };
    let changed = last.as_ref().is_none_or(|(id, data, order)| {
        *id != s.firm_id || data != accounts || *order != sort.sort
    });
    for (entity, built, checking) in containers.iter() {
        if built && !changed {
            continue;
        }
        commands.entity(entity).despawn_related::<Children>();
        let data = if checking { s.recent_checking_accounts.clone() } else { s.recent_bank_accounts.clone() };
        let name = s.name.clone();
        let sorting = sort.clone();
        commands.entity(entity).insert(RecentBuilt).with_children(move |p| {
            spawn_tables(p, &name, &data, &sorting, 1);
        });
    }
    if changed {
        *last = Some((s.firm_id, accounts.clone(), sort.sort));
    }
}

/// Marks a firm recent table container that has been filled.
#[derive(Component)]
pub struct RecentBuilt;

/// # Scroll Table
///
/// Scrolls the recent table of [screen] under [cursor] by [dy]. Returns
/// true when a table consumed the wheel movement. At either end of the
/// table the movement passes to the outer screen.
pub fn scroll_table(
    screen: usize,
    cursor: Vec2,
    dy: f32,
    tables: &mut Query<(&RecentScroll, &ComputedNode, &bevy::ui::UiGlobalTransform, &mut ScrollPosition)>,
    state: &mut RecentTableState,
) -> bool {
    for (table, node, tf, mut scroll) in tables.iter_mut() {
        if table.0 != screen || node.is_empty() {
            continue;
        }
        let scale = if node.inverse_scale_factor > 0.0 { 1.0 / node.inverse_scale_factor } else { 1.0 };
        if !node.contains_point(*tf, cursor * scale) {
            continue;
        }
        let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor).max(0.0);
        let current = scroll.0.y.clamp(0.0, max);
        let next = (current - dy).clamp(0.0, max);
        if (next - current).abs() > 0.01 {
            scroll.0.y = next;
            state.scroll[table.0][table.1] = next;
            return true;
        }
    }
    false
}

/// # Scroll Firm Tables
///
/// Scrolls a recent table under the pointer on the firm screen, in the
/// main window or the popped-out firm window.
pub fn scroll_firm_tables(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    firm: Res<crate::player_firm::PlayerFirmState>,
    windows: Query<(Entity, &Window, Has<bevy::window::PrimaryWindow>, Has<crate::player_firm::FirmPopoutWindow>)>,
    mut tables: Query<(&RecentScroll, &ComputedNode, &bevy::ui::UiGlobalTransform, &mut ScrollPosition)>,
    bodies: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform), With<crate::player_firm::FirmScroll>>,
    mut state: ResMut<RecentTableState>,
    mut routing: ResMut<FirmTableWheel>,
) {
    routing.0 = false;
    for w in wheel.read() {
        if !firm.open {
            continue;
        }
        let dy = match w.unit {
            bevy::input::mouse::MouseScrollUnit::Line => w.y * 28.0,
            bevy::input::mouse::MouseScrollUnit::Pixel => w.y,
        };
        let Some((_, window, _, _)) = windows.iter().find(|(e, _, primary, popout)| {
            *e == w.window && if firm.detached { *popout } else { *primary }
        }) else { continue };
        let Some(cursor) = window.cursor_position() else { continue };
        let inside = bodies.iter().any(|(node, tf)| {
            let scale = if node.inverse_scale_factor > 0.0 { 1.0 / node.inverse_scale_factor } else { 1.0 };
            node.contains_point(*tf, cursor * scale)
        });
        if inside && scroll_table(1, cursor, dy, &mut tables, &mut state) {
            routing.0 = true;
        }
    }
}

/// Whether this frame's mouse wheel scrolled a recent table on the firm screen.
#[derive(Resource, Default)]
pub struct FirmTableWheel(pub bool);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finance_bank_data::is_recent;

    /// # Recent Window Includes Thirty Days
    ///
    /// Checks that the recent window includes today and the previous 29
    /// days, and excludes older and future days.
    #[test]
    fn recent_window_includes_thirty_days() {
        assert!(is_recent(100, 100));
        assert!(is_recent(71, 100));
        assert!(!is_recent(70, 100));
        assert!(!is_recent(101, 100));
    }

    /// # Recent Tables Sort Columns
    ///
    /// Checks numeric and text sorting of recent account tables.
    #[test]
    fn recent_tables_sort_columns() {
        let rows = vec![
            RecentAccount { day: 5, actor: "beta".into(), amount: 9.0, term_days: 30, ..Default::default() },
            RecentAccount { day: 7, actor: "Alpha".into(), amount: 2.0, balance: 20.0, ..Default::default() },
            RecentAccount { day: 6, actor: "gamma".into(), amount: 4.0, term_days: 10, ..Default::default() },
        ];
        let days = |v: Vec<&RecentAccount>| v.iter().map(|r| r.day).collect::<Vec<_>>();
        assert_eq!(days(sorted_accounts(&rows, true, 0, true)), [7, 6, 5]);
        assert_eq!(days(sorted_accounts(&rows, true, 1, false)), [7, 5, 6]);
        assert_eq!(days(sorted_accounts(&rows, true, 2, false)), [7, 6, 5]);
        assert_eq!(days(sorted_accounts(&rows, false, 4, true)), [7, 5, 6]);
        assert_eq!(days(sorted_accounts(&rows, true, 4, true)), [5, 6, 7]);
    }
}
