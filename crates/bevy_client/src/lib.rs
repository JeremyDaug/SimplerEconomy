//! # Bevy UI
//!
//! First Bevy pass for SimplerEconomy: a cartographic Home Hex over a live
//! simulation, an offset title menu whose background is that live sim, an
//! in-game HUD shell, and a 3D boid Market Lens, all on one 3D camera.

pub mod actor_summary;
pub mod boid_instances;
pub mod boids;
pub mod foreign_data;
pub mod foreign_exchange;
pub mod stock_data;
pub mod stock_market;
pub mod stock_overview_data;
pub mod finance_data;
pub mod finance;
pub mod finance_bank_data;
pub mod finance_recent;
pub mod player_firm;
pub mod player_firm_data;
pub mod frame;
pub mod framing;
pub mod good_details;
pub mod hex;
pub mod lens;
pub mod lens_ui;
pub mod palette;
pub mod report;
pub mod update_check;
pub mod scenario;
pub mod scene;
pub mod sim_bridge;
pub mod tech_tree;

use bevy::camera::ScalingMode;
use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use bevy::ui::InteractionDisabled;
use bevy::ui_widgets::Button;

use lens::{GoodPrefs, GoodTooltip, LensCamera, LensOnly, LensPiece, LensState, LENS_ORIGIN};
use palette::{hex, Mood, MoodState, CREAM, INK, PAPER_SHADE, TERRACOTTA};

/// Muted ink for the small FPS readout.
const MUTED_INK: u32 = 0x7A746A;
use scene::*;
use sim_bridge::{poll_sim, Sector, SimCommand, SimSnapshot, ThreadedSim};

/// # App Mode
///
/// Title screen or a running game.
#[derive(States, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AppMode {
    #[default]
    MainMenu,
    Playing,
}

/// # View
///
/// Which view the single 3D camera shows.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    HomeHex,
    MarketLens,
}

/// The selected sector, if any.
#[derive(Resource, Default, Debug)]
pub struct Selection {
    pub sector: Option<Sector>,
    /// True once the Market was clicked while already selected.
    pub open_lens_request: bool,
}

/// Whether the sector flow beads are drawn.
#[derive(Resource, Debug)]
pub struct FlowVisible(pub bool);

impl Default for FlowVisible {
    fn default() -> Self {
        FlowVisible(true)
    }
}

/// Blend from the Home Hex (0) to the Market Lens (1).
#[derive(Resource, Default)]
pub struct CameraBlend(pub f32);

/// The single 3D camera.
#[derive(Component)]
pub struct MainCamera;

/// The shared left detail bar.
#[derive(Component)]
pub struct DetailBar;

/// Container inside the detail bar whose children are rebuilt on change.
#[derive(Component)]
pub struct DetailBody;

/// The bottom bar holding the scrolling market ticker.
#[derive(Component)]
pub struct BottomBar;

/// Lower-right corner button (where the bottom ticker meets the favorites
/// bar) that opens the Hidden Goods pop-out.
#[derive(Component)]
pub struct HiddenCornerButton;

/// Label of the lower-right Hidden Goods corner button.
#[derive(Component)]
pub struct HiddenCornerLabel;

/// Hidden Goods pop-out anchored above the lower-right corner button.
#[derive(Component)]
pub struct HiddenGoodsPopout;

/// Whether the Hidden Goods pop-out is open.
#[derive(Resource, Default, Debug)]
pub struct HiddenPopoutOpen(pub bool);

impl HiddenPopoutOpen {
    pub fn toggle(&mut self) {
        self.0 = !self.0;
    }
}

/// Controls & Shortcuts help pop-out.
#[derive(Component)]
pub struct HelpPanel;

/// Whether the help pop-out is open.
#[derive(Resource, Default, Debug)]
pub struct HelpOpen(pub bool);

impl HelpOpen {
    pub fn toggle(&mut self) {
        self.0 = !self.0;
    }

    pub fn close(&mut self) {
        self.0 = false;
    }
}

/// The offset title menu card, measured so the board centers beside it.
#[derive(Component)]
pub struct TitleMenuPanel;

/// Smoothed Home Hex framing: view height and look-at point.
#[derive(Resource, Debug, Clone, Copy)]
pub struct HomeFraming {
    pub height: f32,
    pub look: Vec3,
    primed: bool,
}

impl Default for HomeFraming {
    fn default() -> Self {
        HomeFraming { height: 34.0, look: Vec3::ZERO, primed: false }
    }
}

/// Right-side bar of starred goods.
#[derive(Component)]
pub struct FavoritesZone;

/// Width of the right-side favorites bar.
pub const FAVORITES_WIDTH: f32 = 340.0;

/// Clipped viewport of the scrolling ticker.
#[derive(Component)]
pub struct TickerViewport;

/// Moving track of ticker items.
#[derive(Component)]
pub struct TickerTrack;

/// UI roots tagged by the mode that shows them.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub struct ModeRoot(pub AppMode);

/// Marks the breadcrumb and screen-navigation row under the top bar.
#[derive(Component)]
pub struct CrumbBar;

/// A menu or HUD button and what it does.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    NewGame,
    LoadGame,
    Editor,
    Mods,
    Settings,
    Quit,
    BgPlayPause,
    BgReset,
    BgSwitch,
    BgJumpIn,
    PlayPause,
    Step,
    /// Speed choice in hundredths: 25 = 0.25x, 50 = 0.5x, 100 = 1x, ...
    Speed(u16),
    CycleMood,
    ToggleFlows,
    MainMenu,
    CrumbHex,
    CrumbLens,
    InspectLens,
    CloseGood,
    SelectSector(Sector),
    ResetView,
    /// Show open-market goods (false) or auction goods (true) in the Market Lens.
    LensGoods(bool),
    ToggleFavorite(usize),
    /// Set a good's color override; None resets it.
    SetColor(usize, Option<u32>),
    SelectGood(usize),
    /// Hide a shown good, or show a hidden one (detail bar button).
    ToggleHidden(usize),
    /// Show a hidden good again (Hidden Goods pop-out row).
    ShowGood(usize),
    /// Show every hidden good again.
    ShowAllGoods,
    /// Open or close the Hidden Goods pop-out (corner button).
    ToggleHiddenPopout,
    /// Open or close the Controls & Shortcuts help pop-out.
    ToggleHelp,
    /// Close the help pop-out.
    CloseHelp,
    /// Open Expanded Good Details for the selected good.
    ExpandGood,
    /// Leave Expanded Good Details and return to the previous screen.
    CloseExpanded,
    /// Chart timeframe on Expanded Good Details.
    SetTimeframe(good_details::Timeframe),
    /// Open or close the Tech Tree screen.
    ToggleTechTree,
    /// Leave the Tech Tree screen.
    CloseTechTree,
    /// Select a tech on the Tech Tree screen.
    SelectTech(usize),
    /// Reset pan and zoom on the Tech Tree screen.
    TechResetView,
    /// Zoom the Tech Tree in (true) or out (false).
    TechZoom(bool),
    /// Show or hide a Tech Tree industry category by index.
    TechCategoryToggle(usize),
    /// Move a Tech Tree industry category left (-1) or right (+1).
    TechCategoryMove(usize, i8),
    /// Show all hidden Tech Tree industry categories.
    TechCategoriesShowAll,
    /// Open or close the Actor Summary screen.
    ToggleActors,
    /// Leave the Actor Summary screen.
    CloseActors,
    /// Select an actor on the Actor Summary screen.
    SelectActor(sim_bridge::ActorKey),
    /// Open the Actor Summary screen (from the firms overview).
    OpenActorSummary,
    /// Open the Actor Summary screen pre-filtered to specific actor categories.
    OpenActorSummaryFiltered(actor_summary::ActorFilter),
    /// Show or hide the all-actor-categories overview in the left box.
    ToggleActorOverview,
    /// Leave the selected actor's details (back to the overview, or close).
    CloseActorDetail,
    /// Show or hide stable labels on the Actor Summary.
    ToggleActorLabels,
    /// Reset the Actor Summary pan and zoom.
    ResetActorView,
    /// Drop category filter on Actor Summary (show All).
    ActorFilterAll,
    /// Toggle one category filter on Actor Summary.
    ActorFilterToggle(sim_bridge::ActorSummaryKind),
    /// Pin or unpin an actor in the Favorites bar.
    ToggleActorPin(sim_bridge::ActorKey),
    /// Sort the Market Lens right-panel collective goods table by column.
    MarketTableSort(frame::MarketSortCol),
    /// Toggle Market Lens collective goods table between 10-day Averages and Daily values.
    MarketTableToggleMode,
    /// Expand or collapse the Market Lens legend.
    ToggleMarketLegend,
    /// Expand or collapse the Actor Summary legend.
    ToggleActorLegend,
    /// Show or hide all Market Lens good labels (selected good is always shown).
    ToggleLensLabels,
    /// Open or close the Foreign Exchange screen.
    ToggleForeign,
    TogglePlayerFirm,
    /// Leave the Foreign Exchange screen.
    CloseForeign,
    /// Sort the Foreign Exchange table by column.
    ForeignSort(foreign_exchange::ForeignSortCol),
    /// Toggle the Foreign Exchange screen between 10-day averages and daily values.
    ForeignToggleMode,
    /// A pooled Foreign Exchange row before it is bound to a good.
    ForeignRow(usize),
    /// Select the good of a Foreign Exchange row; a double-click opens its details.
    ForeignGood(usize),
    /// Focus the Foreign Exchange search box.
    ForeignSearchFocus,
    /// Toggle the Foreign Exchange "imported" filter.
    ForeignToggleImported,
    /// Toggle the Foreign Exchange "exported" filter.
    ForeignToggleExported,
    /// Step the Foreign Exchange minimum border volume filter.
    ForeignCycleVolume,
    /// Clear the Foreign Exchange search and filters.
    ForeignClearFilters,
    /// Open or close the Stock Market screen.
    ToggleStock,
    /// Leave the Stock Market screen.
    CloseStock,
    /// Sort the Stock Market listings by column.
    StockSort(stock_market::StockSortCol),
    /// A pooled Stock Market row before it is bound to a firm.
    StockRow(usize),
    /// Select the firm of a Stock Market row.
    StockFirm(usize),
    /// Expand or collapse the Unlisted section of the Stock Market.
    StockToggleUnlisted,
    /// Show the Stock Market Listings tab (false) or Overview tab (true).
    StockTab(bool),
    /// Select a ranked firm of the Overview in the Listings tab.
    StockOverviewFirm(usize),
    /// A pooled Stock Market favorite mark before it is bound to a firm.
    StockStarSlot(usize),
    /// Focus the Stock Market search box.
    StockSearchFocus,
    /// Toggle the Stock Market "held by me" filter.
    StockToggleMine,
    /// Toggle the Stock Market "favorites" filter.
    StockToggleFavorites,
    /// Step the Stock Market owner type filter.
    StockCycleOwner,
    /// Step the Stock Market sector filter.
    StockCycleSector,
    /// Step the Stock Market minimum market cap filter.
    StockCycleCap,
    /// Step the Stock Market minimum dividend yield filter.
    StockCycleYield,
    /// Clear the Stock Market search and filters.
    StockClearFilters,
    /// Open or close the Finance screen.
    ToggleFinance,
    /// Leave the Finance screen.
    CloseFinance,
    /// Switch automatic and manual player banking.
    FinanceToggleMode,
    /// Select the bank row of a firm.
    FinanceSelect(usize, bool),
    FinanceKind(u8),
    /// Sort the Finance bank list by column.
    FinanceSort(usize),
    /// Filter the Finance bank list by status; 0 shows all.
    FinanceStatus(usize),
    /// Focus the Finance bank search box.
    FinanceSearchFocus,
    /// Clear the Finance bank search and status filter.
    FinanceClear,
    /// Show a Finance view: banks (0), charts (1), or overview (2).
    FinanceTab(usize),
    /// Deposit half the player pop's coin at the chosen savings bank.
    FinanceDepositPop,
    /// Deposit half the player firm's coin at the chosen savings bank.
    FinanceDepositFirm,
    /// Withdraw half the player pop's deposit at the chosen savings bank.
    FinanceWithdrawPop,
    /// Withdraw half the player firm's deposit at the chosen savings bank.
    FinanceWithdrawFirm,
    /// Borrow a quarter of the chosen savings bank's lendable cash for the player pop.
    FinanceBorrowPop,
    /// Repay half the player pop's loan at the chosen savings bank.
    FinanceRepayPop,
    /// A pooled holders table row before it is bound to a holder.
    StockHolderSlot(usize),
    /// Open the details of a holder of the selected firm's shares.
    StockHolder(sim_bridge::ActorKey),
}

/// Text fields the UI refreshes.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiText {
    TopDay,
    TopSummary,
    PlayPause,
    Speed,
    Mood,
    Flows,
    BgPlayPause,
    BgStatus,
    Breadcrumb,
    Fps,
    GoodTooltip,
    FlockLabel(usize),
    DetailTitle,
    SectorLabel(Sector),
}

/// # Asset Root
///
/// The Bevy assets folder. Prefers an `assets` folder next to the executable
/// so a portable build works without the source tree. Falls back to this
/// crate's `assets` folder from the build.
///
/// Returns the assets folder path.
fn asset_root() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let next_to_exe = dir.join("assets");
            if next_to_exe.is_dir() {
                return next_to_exe.to_string_lossy().into_owned();
            }
        }
    }
    concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into()
}

/// # Build App
///
/// The configured app, before running. Split out so tests can step it.
pub fn build_app() -> App {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
        primary_window: Some(Window {
            title: "SimplerEconomy".into(),
            resolution: (1600u32, 900u32).into(),
            ..default()
        }),
            ..default()
        })
        // Prefer assets next to the executable so a portable build finds them.
        // Otherwise resolve assets from this crate's folder even when the binary
        // is launched directly from the workspace root or elsewhere.
        .set(AssetPlugin {
            file_path: asset_root(),
            ..default()
        }),
    )
    .insert_resource(ClearColor(hex(CREAM)))
    .init_state::<AppMode>()
    .init_resource::<View>()
    .init_resource::<ButtonPressGuard>()
    .init_resource::<Selection>()
    .init_resource::<FlowVisible>()
    .init_resource::<CameraBlend>()
    .init_resource::<HomeFraming>()
    .init_resource::<MoodState>()
    .init_resource::<LensState>()
    .init_resource::<lens::LensGoodsView>()
    .init_resource::<lens::LensLabelsOn>()
    .init_resource::<lens::HiddenGoods>()
    .init_resource::<HiddenPopoutOpen>()
    .init_resource::<HelpOpen>()
    .init_resource::<good_details::ExpandedDetails>()
    .init_resource::<tech_tree::TechTreeState>()
    .init_resource::<tech_tree::TechTreeMemory>()
    .init_resource::<actor_summary::ActorSummaryState>()
    .init_resource::<actor_summary::ActorSummarySim>()
    .init_resource::<actor_summary::ActorSummaryMemory>()
    .init_resource::<actor_summary::PackedActors>()
    .init_resource::<actor_summary::ActorCamera>()
    .init_resource::<frame::ActorPrefs>()
    .init_resource::<frame::MarketGoodsTableState>()
    .init_resource::<frame::LegendState>()
    .init_resource::<frame::TickerRightClicks>()
    .init_resource::<frame::GoodLeftClicks>()
    .init_resource::<frame::TickerScroll>()
    .init_resource::<boid_instances::PackedBoids>()
    .add_plugins(boid_instances::BoidInstancePlugin)
    .insert_resource(ThreadedSim::new(0, false))
    .insert_resource(SimSnapshot::default())
    .add_systems(Startup, (setup_camera, spawn_board, lens::spawn_lens, setup_ui, good_details::setup_expanded, tech_tree::setup_tech_tree, foreign_exchange::setup_foreign_exchange, finance::setup_finance, stock_market::setup_stock_market, player_firm::setup_player_firm, spawn_initial_lens).chain())
    .add_observer(on_button)
    .add_observer(on_ticker_right_click)
    .add_observer(on_good_left_click)
    .add_observer(on_popup_button)
    .add_observer(on_extra_ui_button)
    .add_observer(on_foreign_button)
    .add_observer(on_stock_button)
    .add_observer(on_finance_button)
    .add_observer(player_firm::on_firm_button)
    .add_observer(finance_recent::on_sort)
    .add_observer(tech_tree::on_zoom_button)
    .add_observer(tech_tree::on_tech_link)
    .add_systems(Update, lens::track_hidden_world.before(lens::sync_flocks))
    .add_systems(Update, (poll_sim, handle_keys, pick_sector, lens_ui::lens_pointer, lens_navigation, frame::scroll_hidden_goods, good_details::scroll_expanded, tech_tree::scroll_tech_tree, foreign_exchange::scroll_foreign_exchange, player_firm::scroll_player_firm, player_firm::type_bank_rate, player_firm::type_process_search, stock_market::type_search, stock_market::leave_search, stock_market::scroll_stock_market, actor_summary::actor_pointer, sync_popouts, sync_inspection).chain())
    .add_systems(
        Update,
        (
            animate_board,
            update_selection_ring,
            update_home_framing,
            update_camera,
            apply_mood,
            sync_view_lifecycle,
            update_visibility,
            lens::sync_flocks,
            lens::step_lens,
            refresh_ui,
            lens_ui::refresh_lens_ui,
            frame::refresh_frame,
            good_details::refresh_expanded,
            tech_tree::refresh_tech_tree,
            frame::refresh_pills.run_if(frame::pills_dirty),
            frame::scroll_ticker,
            lens::update_anchor_marker,
            place_labels,
        ),
    )
    .add_systems(Update, (actor_summary::sync_actor_fliers, actor_summary::step_actor_summary, actor_summary::refresh_actor_summary, actor_summary::actor_navigation, frame::scroll_favorites, frame::scroll_detail_bar, frame::sync_legends, foreign_exchange::refresh_foreign_exchange, finance::refresh_finance, finance::scroll_finance, finance::resize_finance_charts, finance::type_finance_search, finance::finance_tooltip, stock_market::refresh_stock_market, stock_market::overview::refresh_stock_overview).chain())
    .add_systems(Update, foreign_exchange::foreign_tooltip)
    .add_systems(Update, stock_market::stock_tooltip)
    .add_systems(Update, (player_firm::sync_warmup_banner, player_firm::sync_player_firm, player_firm::sync_firm_window, finance_recent::sync_firm_tables).chain())
    .add_systems(Update, finance_recent::scroll_firm_tables.before(player_firm::scroll_player_firm))
    .init_resource::<DismissedSimError>()
    .add_systems(Update, sync_sim_error_banner.after(poll_sim))
    .add_observer(dismiss_sim_error_banner)
    .add_systems(Update, sim_bridge::poll_requested_detail.after(poll_sim).after(sync_inspection).before(good_details::refresh_expanded))
    .add_systems(Update, (tech_tree::scroll_tech_details, (tech_tree::sync_tech_details, tech_tree::refresh_tech_knowledge).chain().after(tech_tree::refresh_tech_tree)))
    .add_systems(Update, update_fps);
    app.add_plugins(report::ReportPlugin);
    app.add_plugins(update_check::UpdateCheckPlugin);
    app
}

fn setup_camera(mut commands: Commands) {
    // Every 3D stage (Home Hex, Market Lens, Actor Summary) uses flat unlit
    // cartographic materials, so disabling 4x MSAA and skipping an unused
    // directional light keeps frame times well under 33 ms (>= 30 FPS).
    commands.spawn((
        MainCamera,
        Camera3d::default(),
        Msaa::Off,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical { viewport_height: 34.0 },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(0.0, 26.0, 24.0).looking_at(Vec3::ZERO, Vec3::Y),
        AmbientLight { brightness: 650.0, ..default() },
        // No tonemapping, so the flat print colors stay as authored.
        bevy::core_pipeline::tonemapping::Tonemapping::None,
    ));
}

// ---------- UI ----------

fn text(label: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (Text::new(label), TextFont { font_size: FontSize::Px(size), ..default() }, TextColor(hex(color)))
}

fn panel_node() -> Node {
    Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::all(px(14)),
        row_gap: px(8),
        border: UiRect::all(px(2)),
        ..default()
    }
}

/// Spawns a cartographic button. Disabled buttons are placeholders.
fn spawn_button(parent: &mut ChildSpawnerCommands, label: &str, action: UiAction, enabled: bool, width: f32) {
    let mut e = parent.spawn((
        Button,
        action,
        Node {
            width: px(width),
            height: px(38),
            border: UiRect::all(px(2)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(10)),
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(if enabled { CREAM } else { PAPER_SHADE })),
        children![(
            Text::new(if enabled { label.to_string() } else { format!("{label}  (soon)") }),
            TextLayout::no_wrap(),
            TextFont { font_size: FontSize::Px(17.0), ..default() },
            TextColor(hex(if enabled { INK } else { 0x8A8378 })),
        )],
    ));
    if !enabled {
        e.insert(InteractionDisabled);
    }
}

fn setup_ui(mut commands: Commands) {
    // Title screen: offset menu panel on the left.
    commands
        .spawn((
            ModeRoot(AppMode::MainMenu),
            TitleMenuPanel,
            Node { position_type: PositionType::Absolute, left: px(framing::MENU_LEFT), top: px(90), ..panel_node() },
            BackgroundColor(hex(CREAM).with_alpha(0.94)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn(text("SIMPLER ECONOMY", 38.0, INK));
            p.spawn(text("A cartographic market game", 15.0, 0x5E5952));
            p.spawn(Node { height: px(10), ..default() });
            spawn_button(p, "New Game", UiAction::NewGame, true, 260.0);
            spawn_button(p, "Load Game", UiAction::LoadGame, false, 260.0);
            spawn_button(p, "Editor", UiAction::Editor, false, 260.0);
            spawn_button(p, "Mods", UiAction::Mods, false, 260.0);
            spawn_button(p, "Settings", UiAction::Settings, false, 260.0);
            spawn_button(p, "Quit", UiAction::Quit, true, 260.0);
        });

    // Title screen: background sim controls, bottom right.
    commands
        .spawn((
            ModeRoot(AppMode::MainMenu),
            Node {
                position_type: PositionType::Absolute,
                right: px(24),
                bottom: px(24),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(10)),
                row_gap: px(6),
                border: UiRect::all(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM).with_alpha(0.94)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn((text("Background sim", 14.0, INK), UiText::BgStatus));
            p.spawn(Node { column_gap: px(6), ..default() }).with_children(|row| {
                spawn_button(row, "Pause", UiAction::BgPlayPause, true, 90.0);
                spawn_button(row, "Reset", UiAction::BgReset, true, 80.0);
                spawn_button(row, "Switch Example", UiAction::BgSwitch, true, 160.0);
                spawn_button(row, "Jump Into This World", UiAction::BgJumpIn, true, 210.0);
            });
        });

    // Playing: top bar.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(0),
                height: px(52),
                min_height: px(52),
                max_height: px(52),
                flex_wrap: FlexWrap::NoWrap,
                overflow: Overflow::clip(),
                align_items: AlignItems::Center,
                column_gap: px(5),
                padding: UiRect::horizontal(px(12)),
                border: UiRect::bottom(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM).with_alpha(0.95)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn((text("Day 0", 18.0, INK), TextLayout::no_wrap(), UiText::TopDay));
            p.spawn((text("", 14.0, INK), TextLayout::no_wrap(), UiText::TopSummary));
            p.spawn((text("", 12.0, MUTED_INK), TextLayout::no_wrap(), UiText::Fps, bevy::picking::Pickable::IGNORE));
            p.spawn(Node { flex_grow: 1.0, ..default() });
            spawn_button(p, "Pause", UiAction::PlayPause, true, 76.0);
            spawn_button(p, "Step", UiAction::Step, true, 62.0);
            spawn_button(p, "0.25x", UiAction::Speed(25), true, 58.0);
            spawn_button(p, "0.5x", UiAction::Speed(50), true, 52.0);
            spawn_button(p, "1x", UiAction::Speed(100), true, 46.0);
            spawn_button(p, "2x", UiAction::Speed(200), true, 46.0);
            spawn_button(p, "5x", UiAction::Speed(500), true, 46.0);
            spawn_button(p, "Mood: Neutral", UiAction::CycleMood, true, 130.0);
            spawn_button(p, "Flows: On", UiAction::ToggleFlows, true, 100.0);
            spawn_button(p, "Main Menu", UiAction::MainMenu, true, 110.0);
            report::spawn_report_button(p);
            spawn_button(p, "?", UiAction::ToggleHelp, true, 40.0);
        });

    // Playing: dedicated navigation bar directly beneath the top bar.
    // Every in-game screen and side panel starts below it.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            CrumbBar,
            Visibility::Hidden,
            GlobalZIndex(45),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(framing::TOP_BAR_HEIGHT),
                height: px(framing::NAV_BAR_HEIGHT),
                min_height: px(framing::NAV_BAR_HEIGHT),
                max_height: px(framing::NAV_BAR_HEIGHT),
                flex_wrap: FlexWrap::NoWrap,
                overflow: Overflow::clip(),
                align_items: AlignItems::Center,
                column_gap: px(6),
                padding: UiRect::horizontal(px(12)),
                border: UiRect::bottom(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            spawn_button(p, "Region Hex", UiAction::CrumbHex, true, 120.0);
            p.spawn((text(">", 18.0, INK), UiText::Breadcrumb));
            spawn_button(p, "Market Lens", UiAction::CrumbLens, true, 120.0);
            p.spawn(Node { width: px(10), ..default() });
            spawn_button(p, "Tech Tree", UiAction::ToggleTechTree, true, 110.0);
            spawn_button(p, "Actors", UiAction::ToggleActors, true, 90.0);
            spawn_button(p, "Foreign Exchange", UiAction::ToggleForeign, true, 180.0);
            spawn_button(p, "Stock Market", UiAction::ToggleStock, true, 140.0);
            spawn_button(p, "Finance", UiAction::ToggleFinance, true, 100.0);
            spawn_button(p, "My Firm", UiAction::TogglePlayerFirm, true, 110.0);
        });

    // Playing: shared left detail bar, hidden while nothing is selected.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            DetailBar,
            ScrollPosition::default(),
            GlobalZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                top: px(framing::CONTENT_TOP + 10.0),
                bottom: px(58),
                width: px(380),
                overflow: Overflow::scroll_y(),
                min_height: px(0),
                display: Display::None,
                ..panel_node()
            },
            BackgroundColor(hex(CREAM).with_alpha(0.96)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn((text("", 20.0, INK), UiText::DetailTitle));
            p.spawn((DetailBody, Node { flex_direction: FlexDirection::Column, row_gap: px(8), ..default() }));
            spawn_button(p, "Open Market Lens", UiAction::InspectLens, true, 180.0);
        });

    // Playing: lens header controls, top right.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            LensOnly,
            GlobalZIndex(20),
            Node { position_type: PositionType::Absolute, right: px(FAVORITES_WIDTH + 16.0), top: px(framing::CONTENT_TOP + 8.0), column_gap: px(6), ..default() },
        ))
        .with_children(|p| {
            spawn_button(p, "Goods", UiAction::LensGoods(false), true, 84.0);
            spawn_button(p, "Stock Market", UiAction::LensGoods(true), true, 124.0);
            spawn_button(p, "Labels: Off", UiAction::ToggleLensLabels, true, 112.0);
            spawn_button(p, "Reset View", UiAction::ResetView, true, 112.0);
        });

    // Playing: collapsible Market Lens legend, bottom-left above the ticker
    // and dynamically shifted right when the left detail sidebar is open.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            LensOnly,
            frame::MarketLegendBox,
            GlobalZIndex(22),
            bevy::picking::Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                bottom: px(frame::BOTTOM_BAR_HEIGHT + 8.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexStart,
                row_gap: px(4),
                ..default()
            },
        ))
        .with_children(|box_node| {
            box_node
                .spawn((
                    frame::MarketLegendBody,
                    bevy::picking::Pickable::IGNORE,
                    Node {
                        display: Display::None,
                        max_width: px(520),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(2),
                        padding: UiRect::all(px(8)),
                        border: UiRect::all(px(1)),
                        ..default()
                    },
                    BackgroundColor(hex(CREAM).with_alpha(0.94)),
                    BorderColor::all(hex(INK)),
                ))
                .with_children(|p| {
                    p.spawn((text("Market chart: one streamer per good (buyers lead, sellers trail)", 11.0, INK), bevy::picking::Pickable::IGNORE));
                    p.spawn((text("Shapes: points = pops, bricks = firms, stars = gov, cylinders = institutions, diamonds = foreign", 11.0, INK), bevy::picking::Pickable::IGNORE));
                    p.spawn((text("Click: select good  |  Double-click: expanded details  |  Right-click: hide", 11.0, MUTED_INK), bevy::picking::Pickable::IGNORE));
                });
            box_node
                .spawn((
                    Button,
                    UiAction::ToggleMarketLegend,
                    Node {
                        height: px(26),
                        border: UiRect::all(px(1)),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        padding: UiRect::horizontal(px(10)),
                        ..default()
                    },
                    BorderColor::all(hex(INK)),
                    BackgroundColor(hex(CREAM).with_alpha(0.94)),
                ))
                .with_child((
                    Text::new("Legend ^"),
                    TextLayout::no_wrap(),
                    TextFont { font_size: FontSize::Px(12.0), ..default() },
                    TextColor(hex(INK)),
                    frame::MarketLegendToggleLabel,
                    bevy::picking::Pickable::IGNORE,
                ));
        });

    // Playing: bottom bar: full-width scrolling market ticker.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            BottomBar,
            GlobalZIndex(40),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                // Stops short of the lower-right Hidden Goods corner button.
                right: px(frame::HIDDEN_CORNER_WIDTH),
                bottom: px(0),
                height: px(frame::BOTTOM_BAR_HEIGHT),
                align_items: AlignItems::Center,
                border: UiRect::top(px(2)),
                ..default()
            },
            BackgroundColor(hex(CREAM).with_alpha(0.97)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn((
                TickerViewport,
                BackgroundColor(hex(CREAM)),
                Node { flex_grow: 1.0, position_type: PositionType::Relative, height: px(46), overflow: Overflow::clip(), align_items: AlignItems::Center, ..default() },
            ))
            .with_child((
                TickerTrack,
                Node { position_type: PositionType::Absolute, left: px(0), align_items: AlignItems::Center, column_gap: px(22), ..default() },
            ));
        });

    // Playing: lower-right Hidden Goods corner button, filling the corner
    // where the bottom ticker meets the right-side favorites bar.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            HiddenCornerButton,
            Button,
            UiAction::ToggleHiddenPopout,
            GlobalZIndex(45),
            Node {
                position_type: PositionType::Absolute,
                right: px(0),
                bottom: px(0),
                width: px(frame::HIDDEN_CORNER_WIDTH),
                height: px(frame::BOTTOM_BAR_HEIGHT),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect { left: px(2), top: px(2), ..default() },
                ..default()
            },
            BackgroundColor(hex(PAPER_SHADE)),
            BorderColor::all(hex(INK)),
        ))
        .with_child((
            text("Hidden (0)", 14.0, INK),
            HiddenCornerLabel,
            bevy::picking::Pickable::IGNORE,
        ));

    // Playing: Hidden Goods pop-out, anchored above the corner button.
    commands.spawn((
        ModeRoot(AppMode::Playing),
        HiddenGoodsPopout,
        GlobalZIndex(60),
        Node {
            position_type: PositionType::Absolute,
            right: px(8),
            bottom: px(frame::BOTTOM_BAR_HEIGHT + 6.0),
            width: px(frame::HIDDEN_POPOUT_WIDTH),
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
            padding: UiRect::axes(px(8), px(6)),
            border: UiRect::all(px(2)),
            display: Display::None,
            ..default()
        },
        BackgroundColor(hex(CREAM).with_alpha(0.97)),
        BorderColor::all(hex(INK)),
    ));

    // Playing: Controls & Shortcuts help pop-out, below the top bar on the right.
    commands
        .spawn((
            ModeRoot(AppMode::Playing),
            HelpPanel,
            GlobalZIndex(60),
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                top: px(framing::CONTENT_TOP + 8.0),
                width: px(560),
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                padding: UiRect::all(px(10)),
                border: UiRect::all(px(2)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(hex(CREAM).with_alpha(0.97)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn(Node { width: percent(100), align_items: AlignItems::Center, column_gap: px(6), ..default() })
                .with_children(|row| {
                    row.spawn(Node { flex_grow: 1.0, ..default() }).with_child(text("Controls & Shortcuts", 17.0, INK));
                    row.spawn((
                        Button,
                        UiAction::CloseHelp,
                        Node {
                            min_width: px(64),
                            height: px(26),
                            border: UiRect::all(px(1)),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(6)),
                            ..default()
                        },
                        BorderColor::all(hex(INK)),
                        BackgroundColor(hex(CREAM)),
                    ))
                    .with_child(text("Close", 14.0, INK));
                });
            p.spawn((
                Node {
                    width: percent(100),
                    border: UiRect::bottom(px(1)),
                    padding: UiRect::axes(px(4), px(2)),
                    column_gap: px(8),
                    ..default()
                },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(PAPER_SHADE)),
            ))
            .with_children(|row| {
                row.spawn(Node { width: px(210), flex_shrink: 0.0, ..default() }).with_child(text("Control", 13.0, INK));
                row.spawn(Node { flex_grow: 1.0, ..default() }).with_child(text("Action", 13.0, INK));
            });
            for (i, (control, action)) in HELP_CONTROLS.iter().enumerate() {
                p.spawn((
                    Node { width: percent(100), padding: UiRect::axes(px(4), px(2)), column_gap: px(8), ..default() },
                    BackgroundColor(hex(if i % 2 == 0 { CREAM } else { 0xEFE8D8 })),
                ))
                .with_children(|row| {
                    row.spawn(Node { width: px(210), flex_shrink: 0.0, ..default() }).with_child(text(*control, 13.0, INK));
                    row.spawn(Node { flex_grow: 1.0, ..default() }).with_child(text(*action, 13.0, INK));
                });
            }
            p.spawn(text("Esc closes this menu.", 11.0, 0x5E5952));
        });

    // Playing: right-side favorites bar, vertically scrollable.
    commands.spawn((
        ModeRoot(AppMode::Playing),
        FavoritesZone,
        GlobalZIndex(35),
        ScrollPosition::default(),
        Node {
            position_type: PositionType::Absolute,
            right: px(0),
            top: px(framing::CONTENT_TOP),
            bottom: px(48),
            width: px(FAVORITES_WIDTH),
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
            padding: UiRect::all(px(8)),
            border: UiRect::left(px(2)),
            overflow: Overflow::scroll_y(),
            ..default()
        },
        BackgroundColor(hex(PAPER_SHADE).with_alpha(0.95)),
        BorderColor::all(hex(INK)),
    ));

    // Playing: hover tooltip in the lens.
    commands.spawn((
        ModeRoot(AppMode::Playing),
        LensOnly,
        GoodTooltip,
        GlobalZIndex(30),
        bevy::picking::Pickable::IGNORE,
        Node {
            position_type: PositionType::Absolute,
            padding: UiRect::all(px(8)),
            border: UiRect::all(px(2)),
            display: Display::None,
            ..default()
        },
        Visibility::Hidden,
        BackgroundColor(hex(CREAM).with_alpha(0.96)),
        BorderColor::all(hex(INK)),
        children![(text("", 14.0, INK), UiText::GoodTooltip, bevy::picking::Pickable::IGNORE)],
    ));

}


/// Spawns the sector name labels projected over the Home Hex board.
pub(crate) fn spawn_sector_labels(commands: &mut Commands, hidden: bool) {
    for sector in Sector::ALL {
        commands.spawn((
            UiText::SectorLabel(sector),
            // Labels float over the board and must not swallow clicks meant for buttons or sectors.
            bevy::picking::Pickable::IGNORE,
            text(sector.name(), 13.0, INK),
            Node { position_type: PositionType::Absolute, ..default() },
            BackgroundColor(hex(CREAM).with_alpha(0.75)),
            if hidden { Visibility::Hidden } else { Visibility::Inherited },
        ));
    }
}

/// Spawns the flock name labels projected beside each chart flock.
pub fn spawn_flock_labels(commands: &mut Commands, hidden: bool) {
    for slot in 0..lens::MAX_FLOCKS {
        commands.spawn((
            UiText::FlockLabel(slot),
            LensOnly,
            bevy::picking::Pickable::IGNORE,
            text("", 13.0, INK),
            Node { position_type: PositionType::Absolute, padding: UiRect::horizontal(px(3)), ..default() },
            BackgroundColor(hex(CREAM).with_alpha(0.8)),
            if hidden { Visibility::Hidden } else { Visibility::Inherited },
        ));
    }
}

/// Startup: the title menu shows the Home Hex, so only its sector labels
/// and the (hidden) lens stage need deciding; the lens starts unloaded.
fn spawn_initial_lens(mut commands: Commands) {
    spawn_sector_labels(&mut commands, false);
}

/// Controls listed in the help pop-out: only bindings that actually work.
pub const HELP_CONTROLS: &[(&str, &str)] = &[
    ("Space", "Pause or resume the simulation"),
    ("Esc", "Close help, then Hidden Goods, then Expanded Details; in the Market Lens clear the good, then return to the Home Hex"),
    ("W A S D / Arrow keys", "Pan the Market Lens"),
    ("+ or =", "Zoom the Market Lens in"),
    ("-", "Zoom the Market Lens out"),
    ("? or /", "Open or close this help menu"),
    ("Stock Market (navigation row)", "Open the read-only Stock Market: index and volume, sortable listings with favorite marks, the selected firm's charts and holders, and your portfolio"),
    ("Search and filters (Stock Market, Foreign Exchange)", "Click the search box and type a name; the filter buttons narrow the table; Esc leaves the search box"),
    ("Left-click a sector", "Select it and open its detail bar"),
    ("Left-click Market again", "Open the Market Lens"),
    ("Left-click a flock", "Select that good (empty chart clears it)"),
    ("Left-click a ticker pill", "Open that good's detail bar"),
    ("Expand Details (good detail bar)", "Open Expanded Good Details: charts and tables for that good"),
    ("Left-click a favorite", "Open that good's detail bar"),
    ("Right-click a flock", "Hide that good (right-drag pans instead)"),
    ("Double right-click a ticker pill", "Hide that good"),
    ("Double left-click a good (ticker, favorites, or flock)", "Open Expanded Good Details"),
    ("Right-drag or middle-drag", "Pan the Market Lens"),
    ("Scroll wheel", "Zoom the Market Lens or Tech Tree; scroll favorites or the hidden list"),
    ("Drag / Shift+wheel in Tech Tree", "Pan the Tech Tree; Shift+wheel and Alt+wheel scroll vertically and sideways"),
    ("Tech Tree - / +", "Zoom the Tech Tree out or in; Reset View returns to 100%"),
];




/// Remembers the last button press so one pointer press activates one button.
#[derive(Resource, Default)]
pub struct ButtonPressGuard {
    last: Option<(bevy::picking::pointer::PointerId, u32)>,
}

impl ButtonPressGuard {
    /// Returns true when this press should run its button action.
    /// A second delivery of the same pointer in the same frame is ignored.
    pub fn accept(&mut self, pointer: bevy::picking::pointer::PointerId, frame: u32) -> bool {
        if self.last == Some((pointer, frame)) {
            return false;
        }
        self.last = Some((pointer, frame));
        true
    }
}

/// # On Button
///
/// Runs the action of the activated button.
#[allow(clippy::too_many_arguments)]
fn on_button(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    disabled: Query<(), With<InteractionDisabled>>,
    mut bridge: ResMut<ThreadedSim>,
    mut selected_good: ResMut<lens::SelectedGood>,
    mut prefs: ResMut<GoodPrefs>,
    mut hidden: ResMut<lens::HiddenGoods>,
    mut lens_cam: ResMut<LensCamera>,
    mut goods_view: ResMut<lens::LensGoodsView>,
    mut next_mode: ResMut<NextState<AppMode>>,
    mut view: ResMut<View>,
    mut selection: ResMut<Selection>,
    mut mood: ResMut<MoodState>,
    mut flows: ResMut<FlowVisible>,
    mut exit: MessageWriter<AppExit>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
) {
    // PointerClick bubbles from the clicked label up through its button, and a
    // global observer runs once per step of that bubble. Act only on the
    // original target so one click is one action (otherwise a click on the
    // "Pause" label toggled twice and appeared to do nothing).
    if activate.original_event_target() != activate.entity {
        return;
    }
    // Only the left mouse button activates buttons; right-clicks are for
    // hiding (double right-click on a ticker pill) and never select.
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    // A click on a button's label targets the text child; walk up to the button.
    let mut entity = activate.entity;
    while actions.get(entity).is_err() {
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    if disabled.get(entity).is_ok() {
        return;
    }
    let Ok(action) = actions.get(entity) else { return };
    match *action {
        UiAction::NewGame => {
            let current = bridge.example;
            bridge.send(SimCommand::NewGame(current));
            selection.sector = None;
            *view = View::HomeHex;
            next_mode.set(AppMode::Playing);
        }
        UiAction::Quit => {
            exit.write(AppExit::Success);
        }
        UiAction::BgPlayPause | UiAction::PlayPause => bridge.send(SimCommand::TogglePause),
        UiAction::BgReset => bridge.send(SimCommand::Reset),
        UiAction::BgSwitch => {
            let next = bridge.example + 1;
            bridge.send(SimCommand::SwitchExample(next));
        }
        UiAction::BgJumpIn => {
            // Continue the exact live background simulation and seed a player firm.
            bridge.send(SimCommand::JumpIn);
            selection.sector = None;
            *view = View::HomeHex;
            next_mode.set(AppMode::Playing);
        }
        UiAction::Step => bridge.send(SimCommand::StepOnce),
        UiAction::Speed(s) => bridge.send(SimCommand::SetSpeed(s as f32 / 100.0)),
        UiAction::CycleMood => mood.0 = mood.0.next(),
        UiAction::ToggleFlows => flows.0 = !flows.0,
        UiAction::MainMenu => {
            *view = View::HomeHex;
            next_mode.set(AppMode::MainMenu);
        }
        UiAction::CrumbHex => {
            actors_screen.open = false;
            *view = View::HomeHex;
        }
        UiAction::CrumbLens => {
            actors_screen.open = false;
            selection.sector = Some(Sector::Market);
            *view = View::MarketLens;
        }
        UiAction::InspectLens => {
            if selection.sector == Some(Sector::Market) {
                *view = View::MarketLens;
            }
        }
        UiAction::SelectSector(s) => selection.sector = Some(s),
        UiAction::SelectGood(good) => selected_good.0 = Some(good),
        UiAction::CloseGood => {
            selected_good.0 = None;
            selection.sector = None;
        }
        UiAction::ResetView => *lens_cam = LensCamera::default(),
        UiAction::LensGoods(auctions) => {
            *goods_view = if auctions { lens::LensGoodsView::Auctions } else { lens::LensGoodsView::Market };
        }
        UiAction::ToggleFavorite(good) => {
            if !prefs.favorites.remove(&good) {
                prefs.favorites.insert(good);
            }
        }
        UiAction::SetColor(good, color) => match color {
            Some(c) => {
                prefs.colors.insert(good, c);
            }
            None => {
                prefs.colors.remove(&good);
            }
        },
        UiAction::ToggleHidden(good) => hidden.toggle(good),
        UiAction::ShowGood(good) => hidden.show(good),
        UiAction::ShowAllGoods => hidden.show_all(),
        UiAction::ToggleForeign
        | UiAction::TogglePlayerFirm
        | UiAction::CloseForeign
        | UiAction::ForeignSort(_)
        | UiAction::ForeignToggleMode
        | UiAction::ForeignRow(_)
        | UiAction::ForeignGood(_)
        | UiAction::ForeignSearchFocus
        | UiAction::ForeignToggleImported
        | UiAction::ForeignToggleExported
        | UiAction::ForeignCycleVolume
        | UiAction::ForeignClearFilters
        | UiAction::ToggleStock
        | UiAction::CloseStock
        | UiAction::ToggleFinance
        | UiAction::CloseFinance
        | UiAction::FinanceToggleMode
        | UiAction::FinanceSelect(_, _)
        | UiAction::FinanceKind(_)
        | UiAction::FinanceSort(_)
        | UiAction::FinanceStatus(_)
        | UiAction::FinanceSearchFocus
        | UiAction::FinanceClear
        | UiAction::FinanceTab(_)
        | UiAction::FinanceDepositPop
        | UiAction::FinanceDepositFirm
        | UiAction::FinanceWithdrawPop
        | UiAction::FinanceWithdrawFirm
        | UiAction::FinanceBorrowPop
        | UiAction::FinanceRepayPop
        | UiAction::StockSort(_)
        | UiAction::StockRow(_)
        | UiAction::StockFirm(_)
        | UiAction::StockToggleUnlisted
        | UiAction::StockTab(_)
        | UiAction::StockOverviewFirm(_)
        | UiAction::StockStarSlot(_)
        | UiAction::StockSearchFocus
        | UiAction::StockToggleMine
        | UiAction::StockToggleFavorites
        | UiAction::StockCycleOwner
        | UiAction::StockCycleSector
        | UiAction::StockCycleCap
        | UiAction::StockCycleYield
        | UiAction::StockClearFilters
        | UiAction::StockHolderSlot(_)
        | UiAction::StockHolder(_) => {}
        // Handled by `on_popup_button` (this observer is at Bevy's parameter limit).
        UiAction::ToggleHiddenPopout | UiAction::ToggleHelp | UiAction::CloseHelp => {}
        UiAction::ExpandGood | UiAction::CloseExpanded | UiAction::SetTimeframe(_) => {}
        UiAction::ToggleTechTree
        | UiAction::CloseTechTree
        | UiAction::SelectTech(_)
        | UiAction::TechResetView
        | UiAction::TechZoom(_)
        | UiAction::TechCategoryToggle(_)
        | UiAction::TechCategoryMove(_, _)
        | UiAction::TechCategoriesShowAll => {}
        UiAction::ToggleActors
        | UiAction::CloseActors
        | UiAction::SelectActor(_)
        | UiAction::OpenActorSummary
        | UiAction::OpenActorSummaryFiltered(_)
        | UiAction::ToggleActorOverview
        | UiAction::CloseActorDetail
        | UiAction::ToggleActorLabels
        | UiAction::ResetActorView
        | UiAction::ActorFilterAll
        | UiAction::ActorFilterToggle(_)
        | UiAction::ToggleActorPin(_)
        | UiAction::MarketTableSort(_)
        | UiAction::MarketTableToggleMode
        | UiAction::ToggleMarketLegend
        | UiAction::ToggleActorLegend
        | UiAction::ToggleLensLabels => {}
        UiAction::LoadGame | UiAction::Editor | UiAction::Mods | UiAction::Settings => {}
    }
}


/// Stock Market and Finance screen state, grouped so [handle_keys] stays
/// within Bevy's system parameter limit.
#[derive(bevy::ecs::system::SystemParam)]
struct ScreenStates<'w> {
    stock: ResMut<'w, stock_market::StockMarketState>,
    finance: ResMut<'w, finance::FinanceState>,
}

fn handle_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut view: ResMut<View>,
    mode: Res<State<AppMode>>,
    mut selected_good: ResMut<lens::SelectedGood>,
    mut bridge: ResMut<ThreadedSim>,
    mut help: ResMut<HelpOpen>,
    mut popout: ResMut<HiddenPopoutOpen>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    mut tech_tree: ResMut<tech_tree::TechTreeState>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
    mut foreign: ResMut<foreign_exchange::ForeignExchangeState>,
    mut screens: ScreenStates,
    mut search_focus: ResMut<stock_market::SearchFocus>,
    mut player_firm: ResMut<player_firm::PlayerFirmState>,
    popout_windows: Query<&Window, With<player_firm::FirmPopoutWindow>>,
    primary_windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    let playing = *mode.get() == AppMode::Playing;
    let firm_focused = if player_firm.detached {
        popout_windows.iter().any(|w| w.focused)
    } else {
        primary_windows.iter().any(|w| w.focused)
    };
    let typing = (player_firm.search_typing() && firm_focused) || player_firm.rate_input_focus.is_some() || search_focus.0 != stock_market::SearchTarget::None || (screens.finance.open && screens.finance.search_focus);
    // View shortcuts apply only while a game is running.
    if !playing {
        return;
    }
    if playing && keys.just_pressed(KeyCode::Slash) && !typing {
        help.toggle();
    }
    if keys.just_pressed(KeyCode::Escape) && playing && help.0 {
        // Esc closes the help menu first.
        help.close();
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && popout.0 {
        // Then the Hidden Goods pop-out.
        popout.0 = false;
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && tech_tree.open {
        // Then the Tech Tree returns to the screen under it.
        tech_tree.open = false;
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && actors_screen.open {
        // Then the Actor Summary returns to the screen under it.
        actors_screen.open = false;
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && expanded.is_open() {
        // Then Expanded Good Details returns to the screen it was opened from.
        expanded.good = None;
        bridge.send(SimCommand::InspectGood(None));
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && foreign.open {
        // Escape first leaves the Foreign Exchange search box, then the screen.
        if search_focus.0 == stock_market::SearchTarget::Foreign {
            search_focus.0 = stock_market::SearchTarget::None;
            return;
        }
        // Then the Foreign Exchange screen returns to the view under it.
        foreign.close();
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && screens.finance.open {
        // Escape first leaves the Finance search box, then the screen.
        if screens.finance.search_focus {
            screens.finance.search_focus = false;
            return;
        }
        // Then the Finance screen returns to the view under it.
        screens.finance.close();
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && screens.stock.open {
        // Escape first leaves the Stock Market search box, then the screen.
        if search_focus.0 == stock_market::SearchTarget::Stock {
            search_focus.0 = stock_market::SearchTarget::None;
            return;
        }
        // Then the Stock Market screen returns to the view under it.
        screens.stock.close();
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && playing && player_firm.open && firm_focused {
        // Escape first leaves the process search box, then the screen.
        if player_firm.proc_search_focus {
            player_firm.proc_search_focus = false;
            return;
        }
        // Then the Player Firm screen returns to the view under it.
        player_firm.close();
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && *view == View::MarketLens {
        // Esc clears a selected good first, then leaves the lens.
        if selected_good.0.is_some() {
            selected_good.0 = None;
        } else {
            *view = View::HomeHex;
        }
    }
    if *mode.get() == AppMode::Playing && keys.just_pressed(KeyCode::Space) && !typing {
        bridge.send(SimCommand::TogglePause);
    }
}

/// # On Popup Button
///
/// Opens or closes the Hidden Goods pop-out and the help menu. Kept apart
/// from [on_button], which is at the system parameter limit.
fn on_popup_button(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    mut popout: ResMut<HiddenPopoutOpen>,
    mut help: ResMut<HelpOpen>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    mut tech_tree: ResMut<tech_tree::TechTreeState>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
    mut actor_prefs: ResMut<frame::ActorPrefs>,
    mut actor_cam: ResMut<actor_summary::ActorCamera>,
    selected_good: Res<lens::SelectedGood>,
    view: Res<View>,
    mut bridge: ResMut<ThreadedSim>,
    mut foreign: ResMut<foreign_exchange::ForeignExchangeState>,
    mut player_firm: ResMut<player_firm::PlayerFirmState>,
) {
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    if activate.original_event_target() != activate.entity {
        return;
    }
    let mut entity = activate.entity;
    while actions.get(entity).is_err() {
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    let Ok(action) = actions.get(entity) else { return };
    match *action {
        UiAction::ToggleHiddenPopout => popout.toggle(),
        UiAction::ToggleHelp => help.toggle(),
        UiAction::CloseHelp => help.close(),
        UiAction::ToggleTechTree => {
            if tech_tree.open {
                tech_tree.open = false;
            } else {
                tech_tree.begin_open();
            }
            foreign.close();
            if !player_firm.detached {
                player_firm.close();
            }
            if tech_tree.open {
                actors_screen.open = false;
            }
            if tech_tree.open && expanded.is_open() {
                expanded.good = None;
                bridge.send(SimCommand::InspectGood(None));
            }
        }
        UiAction::CloseTechTree => tech_tree.open = false,
        UiAction::ToggleActors => {
            actors_screen.open = !actors_screen.open;
            foreign.close();
            if !player_firm.detached {
                player_firm.close();
            }
            if actors_screen.open {
                tech_tree.open = false;
                if expanded.is_open() {
                    expanded.good = None;
                    bridge.send(SimCommand::InspectGood(None));
                }
            }
        }
        UiAction::CloseActors => actors_screen.open = false,
        UiAction::SelectActor(key) => {
            actors_screen.selected = Some(key);
            // Pinned actors in the Favorites bar open the Actor Summary.
            if !actors_screen.open {
                actors_screen.open = true;
                tech_tree.open = false;
                if expanded.is_open() {
                    expanded.good = None;
                    bridge.send(SimCommand::InspectGood(None));
                }
            }
        }
        UiAction::OpenActorSummary => {
            actors_screen.open = true;
            actors_screen.selected = None;
            actors_screen.filter = actor_summary::ActorFilter::all();
            actors_screen.overview = true;
            tech_tree.open = false;
            if expanded.is_open() {
                expanded.good = None;
                bridge.send(SimCommand::InspectGood(None));
            }
        }
        UiAction::OpenActorSummaryFiltered(filter) => {
            actors_screen.open = true;
            actors_screen.selected = None;
            actors_screen.filter = filter;
            actors_screen.overview = false;
            tech_tree.open = false;
            if expanded.is_open() {
                expanded.good = None;
                bridge.send(SimCommand::InspectGood(None));
            }
        }
        UiAction::ActorFilterAll => {
            actors_screen.filter = actor_summary::ActorFilter::all();
        }
        UiAction::ActorFilterToggle(kind) => {
            actors_screen.filter.toggle(kind);
            if actors_screen.selected.is_some_and(|k| !actors_screen.filter.matches_key(k)) {
                actors_screen.selected = None;
            }
        }
        UiAction::TechResetView => tech_tree.reset_view(),
        UiAction::TechCategoryToggle(idx) => tech_tree.toggle_category(idx),
        UiAction::TechCategoryMove(idx, delta) => tech_tree.move_category(idx, delta),
        UiAction::TechCategoriesShowAll => tech_tree.show_all_categories(),
        UiAction::ToggleActorOverview => {
            actors_screen.overview = !actors_screen.overview;
            if actors_screen.overview {
                actors_screen.selected = None;
            }
        }
        UiAction::CloseActorDetail => actors_screen.selected = None,
        UiAction::ToggleActorLabels => actors_screen.labels_on = !actors_screen.labels_on,
        UiAction::ToggleActorPin(key) => actor_prefs.toggle(key),
        UiAction::ResetActorView => *actor_cam = actor_summary::ActorCamera::default(),
        UiAction::SelectTech(tech) => tech_tree.selected = Some(tech),
        UiAction::ExpandGood => {
            if let Some(good) = selected_good.0 {
                tech_tree.open = false;
                expanded.from_lens = *view == View::MarketLens;
                expanded.good = Some(good);
                bridge.send(SimCommand::InspectGood(Some(good)));
            }
        }
        UiAction::CloseExpanded => {
            if expanded.is_open() {
                expanded.good = None;
                bridge.send(SimCommand::InspectGood(None));
            }
        }
        UiAction::SetTimeframe(tf) => expanded.timeframe = tf,
        _ => {}
    }
}


/// # On Foreign Button
///
/// Opens, closes, sorts, and selects on the Foreign Exchange screen.
#[allow(clippy::too_many_arguments)]
fn on_foreign_button(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    time: Res<Time>,
    mode: Res<State<AppMode>>,
    mut foreign: ResMut<foreign_exchange::ForeignExchangeState>,
    mut player_firm: ResMut<player_firm::PlayerFirmState>,
    mut tech_tree: ResMut<tech_tree::TechTreeState>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    mut selected_good: ResMut<lens::SelectedGood>,
    snapshot: Res<SimSnapshot>,
    view: Res<View>,
    mut bridge: ResMut<ThreadedSim>,
) {
    if activate.original_event_target() != activate.entity {
        return;
    }
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    let mut entity = activate.entity;
    while actions.get(entity).is_err() {
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    let Ok(action) = actions.get(entity) else { return };
    match *action {
        UiAction::CrumbHex | UiAction::CrumbLens | UiAction::MainMenu => {
            foreign.close();
            // A popped-out firm stays in its own window while the main window changes view.
            if *action == UiAction::MainMenu || !player_firm.detached {
                player_firm.close();
            }
        }
        UiAction::ToggleForeign => {
            if foreign.open {
                foreign.close();
            } else if *mode.get() == AppMode::Playing {
                foreign.open_screen();
                if !player_firm.detached {
                    player_firm.close();
                }
                tech_tree.open = false;
                actors_screen.open = false;
                if expanded.is_open() {
                    expanded.good = None;
                    bridge.send(SimCommand::InspectGood(None));
                }
            }
        }
        UiAction::TogglePlayerFirm => {
            if player_firm.open && player_firm.detached {
                // My Firm while popped out brings the view back into the main window.
                player_firm.detached = false;
            } else if player_firm.open {
                player_firm.close();
            } else if *mode.get() == AppMode::Playing {
                player_firm.open_for(snapshot.player_firm_id);
                foreign.close();
                tech_tree.open = false;
                actors_screen.open = false;
                if expanded.is_open() {
                    expanded.good = None;
                    bridge.send(SimCommand::InspectGood(None));
                }
            }
        }
        UiAction::CloseForeign => foreign.close(),
        UiAction::ForeignSort(col) => foreign.toggle_sort(col),
        UiAction::ForeignToggleMode => foreign.use_daily = !foreign.use_daily,
        UiAction::ForeignGood(good) => {
            if foreign.click_row(good, time.elapsed_secs_f64()) {
                // Double-click: open Expanded Good Details over this screen.
                selected_good.0 = Some(good);
                expanded.from_lens = *view == View::MarketLens;
                expanded.good = Some(good);
                bridge.send(SimCommand::InspectGood(Some(good)));
            }
        }
        _ => {}
    }
}

/// Handles Market Lens goods table controls, label toggle, and collapsible legend toggles.
fn on_extra_ui_button(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    mut market_table: ResMut<frame::MarketGoodsTableState>,
    mut legends: ResMut<frame::LegendState>,
    mut lens_labels: ResMut<lens::LensLabelsOn>,
) {
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    if activate.original_event_target() != activate.entity {
        return;
    }
    let mut entity = activate.entity;
    while actions.get(entity).is_err() {
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    let Ok(action) = actions.get(entity) else { return };
    match *action {
        UiAction::MarketTableSort(col) => market_table.toggle_sort(col),
        UiAction::MarketTableToggleMode => market_table.toggle_mode(),
        UiAction::ToggleMarketLegend => legends.market_open = !legends.market_open,
        UiAction::ToggleActorLegend => legends.actors_open = !legends.actors_open,
        UiAction::ToggleLensLabels => lens_labels.0 = !lens_labels.0,
        _ => {}
    }
}

/// # Sync Inspection
///
/// While Expanded Good Details is open, follows the selected good: a
/// ticker pill or favorite clicked meanwhile switches the screen to that
/// good and asks the sim thread for its detail (even while paused).
/// Leaving play closes the screen.
fn sync_inspection(
    mode: Res<State<AppMode>>,
    selected_good: Res<lens::SelectedGood>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    mut bridge: ResMut<ThreadedSim>,
    mut last_selected: Local<Option<usize>>,
) {
    if *mode.get() != AppMode::Playing && expanded.is_open() {
        expanded.good = None;
        bridge.send(SimCommand::InspectGood(None));
    }
    if expanded.is_open() && selected_good.0 != *last_selected {
        if let Some(good) = selected_good.0 {
            if expanded.good != Some(good) {
                expanded.good = Some(good);
                bridge.send(SimCommand::InspectGood(Some(good)));
            }
        }
    }
    *last_selected = selected_good.0;
}

/// # On Good Left Click
///
/// A left-click on a bottom ticker pill or a favorites row selects that
/// good as before. A second left-click on the same good within
/// [frame::DOUBLE_LEFT_CLICK_SECS] also opens Expanded Good Details for
/// it, remembering whether it was opened from the Market Lens so Back
/// and Esc return there.
#[allow(clippy::too_many_arguments)]
fn on_good_left_click(
    click: On<bevy::picking::events::PointerClick>,
    pills: Query<&frame::PillGood>,
    parents: Query<&ChildOf>,
    time: Res<Time>,
    view: Res<View>,
    mode: Res<State<AppMode>>,
    mut clicks: ResMut<frame::GoodLeftClicks>,
    mut selected_good: ResMut<lens::SelectedGood>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    mut bridge: ResMut<ThreadedSim>,
) {
    if click.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    if click.original_event_target() != click.entity {
        return;
    }
    if *mode.get() != AppMode::Playing {
        return;
    }
    let mut entity = click.entity;
    let good = loop {
        if let Ok(pill) = pills.get(entity) {
            break pill.0;
        }
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => {
                // A left-click on anything else breaks a pending pair.
                clicks.reset();
                return;
            }
        }
    };
    if clicks.click(good, time.elapsed_secs_f64()) {
        selected_good.0 = Some(good);
        expanded.from_lens = *view == View::MarketLens;
        expanded.good = Some(good);
        bridge.send(SimCommand::InspectGood(Some(good)));
    }
}

/// # On Ticker Right Click
///
/// Double right-click on a bottom ticker pill hides that good. A single
/// right-click only records the good and time.
fn on_ticker_right_click(
    click: On<bevy::picking::events::PointerClick>,
    pills: Query<&frame::PillGood, With<frame::TickerPill>>,
    parents: Query<&ChildOf>,
    time: Res<Time>,
    mut clicks: ResMut<frame::TickerRightClicks>,
    mut hidden: ResMut<lens::HiddenGoods>,
) {
    if click.button != bevy::picking::pointer::PointerButton::Secondary {
        return;
    }
    if click.original_event_target() != click.entity {
        return;
    }
    let mut entity = click.entity;
    let good = loop {
        if let Ok(pill) = pills.get(entity) {
            break pill.0;
        }
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    };
    if clicks.click(good, time.elapsed_secs_f64()) {
        hidden.hide(good);
    }
}

/// # Sync Popouts
///
/// Shows or hides the help pop-out and the Hidden Goods pop-out, updates
/// the lower-right corner button's "Hidden (N)" count, and tints that
/// button while its pop-out is open. Leaving play closes both pop-outs.
#[allow(clippy::type_complexity)]
fn sync_popouts(
    mode: Res<State<AppMode>>,
    mut help: ResMut<HelpOpen>,
    mut popout: ResMut<HiddenPopoutOpen>,
    hidden: Res<lens::HiddenGoods>,
    mut panels: Query<(Entity, &mut Node), Or<(With<HelpPanel>, With<HiddenGoodsPopout>)>>,
    helps: Query<(), With<HelpPanel>>,
    mut corners: Query<&mut BackgroundColor, With<HiddenCornerButton>>,
    mut corner_labels: Query<&mut Text, With<HiddenCornerLabel>>,
) {
    if *mode.get() != AppMode::Playing {
        if help.0 {
            help.0 = false;
        }
        if popout.0 {
            popout.0 = false;
        }
    }
    for (entity, mut node) in panels.iter_mut() {
        let open = if helps.get(entity).is_ok() { help.0 } else { popout.0 };
        let want = if open { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
    let corner_text = format!("Hidden ({})", hidden.goods.len());
    for mut t in corner_labels.iter_mut() {
        if t.0 != corner_text {
            t.0 = corner_text.clone();
        }
    }
    for mut bg in corners.iter_mut() {
        let want = hex(if popout.0 { 0xF1DFA8 } else { PAPER_SHADE });
        if bg.0 != want {
            bg.0 = want;
        }
    }
}

/// # Pointer Over UI
///
/// Whether the mouse is over a UI node.
fn pointer_over_ui(hover: &HoverMap, nodes: &Query<(), With<Node>>) -> bool {
    hover.values().any(|hits| hits.keys().any(|e| nodes.get(*e).is_ok()))
}

/// # Pick Sector
///
/// On a left click over the board, casts the cursor ray onto the ground
/// plane and selects the sector there. Clicking the Market while it is
/// already selected opens the Market Lens while playing.
#[allow(clippy::too_many_arguments)]
fn pick_sector(
    buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    hover: Res<HoverMap>,
    nodes: Query<(), With<Node>>,
    mode: Res<State<AppMode>>,
    mut selection: ResMut<Selection>,
    mut next_view: ResMut<View>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
    tech_tree: Res<tech_tree::TechTreeState>,
    mut foreign: ResMut<foreign_exchange::ForeignExchangeState>,
    mut player_firm: ResMut<player_firm::PlayerFirmState>,
    snapshot: Res<SimSnapshot>,
) {
    if *next_view != View::HomeHex || actors_screen.open || tech_tree.open || foreign.open || (player_firm.open && !player_firm.detached) {
        return;
    }
    if !buttons.just_pressed(MouseButton::Left) || pointer_over_ui(&hover, &nodes) {
        return;
    }
    let (Ok(window), Ok((camera, cam_tf))) = (windows.single(), cameras.single()) else { return };
    let Some(cursor) = window.cursor_position() else { return };
    let Ok(ray) = camera.viewport_to_world(cam_tf, cursor) else { return };
    let dir = ray.direction.as_vec3();
    if dir.y.abs() < 1e-5 {
        return;
    }
    let t = -ray.origin.y / dir.y;
    if t < 0.0 {
        return;
    }
    let hit = ray.origin + dir * t;
    if let Some(sector) = hex::sector_at(Vec2::new(hit.x, hit.z)) {
        if selection.sector == Some(sector) && *mode.get() == AppMode::Playing {
            match sector {
                Sector::Market => *next_view = View::MarketLens,
                Sector::Firms => {
                    actors_screen.filter = actor_summary::ActorFilter::firms_only();
                    actors_screen.selected = None;
                    actors_screen.overview = false;
                    actors_screen.open = true;
                }
                Sector::Pops => {
                    actors_screen.filter = actor_summary::ActorFilter::pops_only();
                    actors_screen.selected = None;
                    actors_screen.overview = false;
                    actors_screen.open = true;
                }
                Sector::Government => {
                    actors_screen.filter = actor_summary::ActorFilter::gov_and_institutions();
                    actors_screen.selected = None;
                    actors_screen.overview = false;
                    actors_screen.open = true;
                }
                Sector::Harbor => foreign.open_screen(),
                Sector::Player => player_firm.open_for(snapshot.player_firm_id),
                _ => {}
            }
        }
        selection.sector = Some(sector);
    } else {
        selection.sector = None;
    }
}

// ---------- animation ----------

fn animate_board(
    time: Res<Time>,
    snapshot: Res<SimSnapshot>,
    mood: Res<MoodState>,
    flows: Res<FlowVisible>,
    blend: Res<CameraBlend>,
    expanded: Res<good_details::ExpandedDetails>,
    mut smoke: Query<(&mut SmokePuff, &mut Transform, &mut Visibility), (Without<Ship>, Without<TownMotion>, Without<FlowBead>)>,
    mut ships: Query<(&Ship, &mut Transform), (Without<TownMotion>, Without<FlowBead>)>,
    mut towns: Query<(&TownMotion, &mut Transform), Without<FlowBead>>,
    mut beads: Query<(&mut FlowBead, &mut Transform, &mut Visibility)>,
    mut sails: Query<(&WindmillSail, &mut Transform), (Without<Ship>, Without<TownMotion>, Without<FlowBead>, Without<SmokePuff>)>,
) {
    // The board is hidden behind the Market Lens or covered by Expanded
    // Good Details, so its animations can rest there.
    if blend.0 > 0.5 || expanded.is_open() {
        return;
    }
    let t = time.elapsed_secs();
    let dt = time.delta_secs();
    let firm_activity = snapshot.sector(Sector::Firms).activity.max(0.25);
    let (_, density) = mood.0.smoke();
    for (mut puff, mut tf, mut vis) in smoke.iter_mut() {
        puff.phase = (puff.phase + dt * puff.speed * (0.6 + firm_activity)).fract();
        let ph = puff.phase;
        tf.translation = puff.origin + scene::screen_up() * (ph * 1.6) + Vec3::X * (ph * 0.5);
        let size = (0.35 + ph * 0.75) * firm_activity.sqrt() * density.min(1.4);
        tf.scale = Vec3::splat(size.max(0.05));
        // Thin the puffs when the mood asks for less smoke.
        *vis = if density < 1.0 && puff.phase > 0.75 { Visibility::Hidden } else { Visibility::Inherited };
    }
    for (sail, mut tf) in sails.iter_mut() {
        // Keep the sail plate parallel to the view and spin it in that plane.
        tf.rotation = scene::billboard_rotation() * Quat::from_rotation_z(t * sail.speed);
    }
    for (ship, mut tf) in ships.iter_mut() {
        let span = 13.0;
        let x = ((t * ship.speed + ship.offset).rem_euclid(span)) - span / 2.0;
        let x = if ship.dir < 0.0 { -x } else { x };
        let bob = (t * 1.1 + ship.offset).sin() * 0.06;
        tf.translation = Vec3::new(x, ship.lane_y() + bob, ship.lane);
        // Face the direction of travel by mirroring the flat sprite.
        let w = tf.scale.x.abs();
        tf.scale.x = if ship.dir < 0.0 { -w } else { w };
        tf.rotation = scene::billboard_rotation() * Quat::from_rotation_z((t * 0.9 + ship.offset).sin() * 0.03);
    }
    for (m, mut tf) in towns.iter_mut() {
        let a = t * m.speed + m.phase;
        tf.translation = m.center + Vec3::new(a.cos() * m.radius, 0.0, a.sin() * m.radius * 0.7);
    }
    for (mut bead, mut tf, mut vis) in beads.iter_mut() {
        bead.t = (bead.t + dt * bead.speed).fract();
        // Quadratic curve bowed sideways from the straight line.
        let a = bead.from;
        let b = bead.to;
        let mid = (a + b) / 2.0;
        let side = (b - a).perp().normalize_or_zero() * bead.bend;
        let ctrl = mid + side;
        let u = bead.t;
        let p = a * (1.0 - u) * (1.0 - u) + ctrl * 2.0 * (1.0 - u) * u + b * u * u;
        tf.translation = Vec3::new(p.x, 0.4, p.y);
        *vis = if flows.0 { Visibility::Inherited } else { Visibility::Hidden };
    }
}

fn update_selection_ring(
    selection: Res<Selection>,
    view: Res<View>,
    time: Res<Time>,
    blend: Res<CameraBlend>,
    expanded: Res<good_details::ExpandedDetails>,
    mut rings: Query<(&mut Transform, &mut Visibility), With<SelectionRing>>,
) {
    let board_shown = blend.0 <= 0.5 && !expanded.is_open();
    for (mut tf, mut vis) in rings.iter_mut() {
        match selection.sector {
            Some(sector) if *view == View::HomeHex && board_shown => {
                let c = hex::sector_center(sector);
                let pulse = 1.0 + (time.elapsed_secs() * 2.0).sin() * 0.05;
                let size = if sector == Sector::Market { 2.0 } else { 2.6 } * pulse;
                tf.translation = Vec3::new(c.x, 0.0, c.y) + scene::toward_camera() * 2.2;
                tf.scale = Vec3::splat(size);
                set_vis(&mut vis, Visibility::Inherited);
            }
            _ => set_vis(&mut vis, Visibility::Hidden),
        }
    }
}

/// # Update Home Framing
///
/// Measures the side panels and eases the Home Hex framing toward the
/// target: larger, filling the space between the top bar and the bottom
/// ticker on the hub, and centered in the open space beside the panels.
#[allow(clippy::too_many_arguments)]
fn update_home_framing(
    time: Res<Time>,
    mode: Res<State<AppMode>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    menu: Query<&ComputedNode, With<TitleMenuPanel>>,
    detail: Query<&Node, With<DetailBar>>,
    mut framing: ResMut<HomeFraming>,
) {
    let Ok(window) = windows.single() else { return };
    let size = (window.width(), window.height());
    if size.0 < 1.0 || size.1 < 1.0 {
        return;
    }
    let is_menu = *mode.get() == AppMode::MainMenu;
    let (left_inset, right_inset) = if is_menu {
        let width = menu
            .single()
            .ok()
            .filter(|c| c.size.x > 1.0)
            .map(|c| c.size.x * c.inverse_scale_factor)
            .unwrap_or(framing::MENU_FALLBACK_WIDTH);
        (framing::MENU_LEFT + width + framing::MENU_RIGHT_GAP, 0.0)
    } else {
        let detail_open = detail.iter().any(|n| n.display != Display::None);
        let left = if detail_open { framing::DETAIL_BAR_RIGHT_EDGE } else { 0.0 };
        (left, FAVORITES_WIDTH)
    };
    let band = framing::vertical_band(size.1, is_menu, frame::BOTTOM_BAR_HEIGHT);
    let (height, mut look) = framing::home_framing(size, band, left_inset, right_inset);
    look.x = if is_menu {
        framing::keep_menu_board_on_screen(look.x, height, size, 16.0)
    } else {
        framing::keep_board_on_screen(look.x, height, size, 16.0)
    };
    if !framing.primed {
        framing.height = height;
        framing.look = look;
        framing.primed = true;
        return;
    }
    // Settled: stop writing the resource so the camera (and everything
    // that follows it) is not re-dirtied every frame.
    if (height - framing.height).abs() < 1e-3 && framing.look.distance(look) < 1e-3 {
        if framing.height != height || framing.look != look {
            framing.height = height;
            framing.look = look;
        }
        return;
    }
    let k = 1.0 - (-time.delta_secs() * 7.0).exp();
    let next_height = framing.height + (height - framing.height) * k;
    let next_look = framing.look.lerp(look, k);
    framing.height = next_height;
    framing.look = next_look;
}

/// # Update Camera
///
/// Moves the single camera between the orthographic Home Hex framing and
/// the perspective Market Lens framing.
fn update_camera(
    time: Res<Time>,
    view: Res<View>,
    lens_cam: Res<LensCamera>,
    home: Res<HomeFraming>,
    mut blend: ResMut<CameraBlend>,
    mut cams: Query<(&mut Transform, &mut Projection), With<MainCamera>>,
    actors_screen: Res<actor_summary::ActorSummaryState>,
    actor_cam: Res<actor_summary::ActorCamera>,
) {
    // The Actor Summary shares the lens framing: face-on to the chart plane.
    let target = if *view == View::MarketLens || actors_screen.open { 1.0 } else { 0.0 };
    let step = time.delta_secs() * 1.4;
    let mut next_blend = blend.0;
    if next_blend < target {
        next_blend = (next_blend + step).min(target);
    } else if next_blend > target {
        next_blend = (next_blend - step).max(target);
    }
    if blend.0 != next_blend {
        blend.0 = next_blend;
    }
    let s = next_blend;
    let e = s * s * (3.0 - 2.0 * s);
    let hex_look = home.look;
    let hex_pos = hex_look + framing::HEX_EYE_OFFSET;
    // The Actor Summary has its own pan and zoom.
    let (cam_pan, cam_zoom) = if actors_screen.open { (actor_cam.pan, actor_cam.zoom) } else { (lens_cam.pan, lens_cam.zoom) };
    let pan = Vec3::new(cam_pan.x, cam_pan.y, 0.0);
    // Face-on to the chart plane so X is screen right and Y is screen up.
    let lens_pos = LENS_ORIGIN + pan + Vec3::new(0.0, 0.0, 30.0);
    let lens_look = LENS_ORIGIN + pan;
    for (mut tf, mut proj) in cams.iter_mut() {
        let pos = hex_pos.lerp(lens_pos, e);
        let look = hex_look.lerp(lens_look, e);
        let want_tf = Transform::from_translation(pos).looking_at(look, Vec3::Y);
        // Only write when something moved, so a still camera does not
        // re-propagate transforms or re-project labels every frame.
        if tf.translation != want_tf.translation || tf.rotation != want_tf.rotation || tf.scale != want_tf.scale {
            *tf = want_tf;
        }
        let lens_height = LENS_VIEW_HEIGHT / cam_zoom;
        let height = home.height + (lens_height - home.height) * e;
        let same = matches!(&*proj, Projection::Orthographic(o) if matches!(o.scaling_mode, ScalingMode::FixedVertical { viewport_height } if viewport_height == height));
        if !same {
            *proj = Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical { viewport_height: height },
                ..OrthographicProjection::default_3d()
            });
        }
    }
}

/// Viewport height of the lens at zoom 1.
pub const LENS_VIEW_HEIGHT: f32 = 22.0;

/// # Lens Navigation
///
/// Pans the Market Lens with right- or middle-drag and WASD or arrow keys,
/// and zooms with the mouse wheel or +/-.
#[allow(clippy::too_many_arguments)]
fn lens_navigation(
    time: Res<Time>,
    view: Res<View>,
    mode: Res<State<AppMode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    windows: Query<(Entity, &Window), With<bevy::window::PrimaryWindow>>,
    hover: Res<HoverMap>,
    nodes: Query<(), With<Node>>,
    mut lens_cam: ResMut<LensCamera>,
    mut last_cursor: Local<Option<Vec2>>,
    player_firm: Res<player_firm::PlayerFirmState>,
) {
    let primary_window = windows.iter().next().map(|(e, _)| e);
    let wheel_delta: f32 = wheel.read().filter(|w| primary_window.is_none_or(|id| w.window == id)).map(|w| w.y).sum();
    if *view != View::MarketLens || *mode.get() != AppMode::Playing {
        *last_cursor = None;
        return;
    }
    let cursor = windows.single().ok().and_then(|(_, w)| w.cursor_position());
    let over_ui = hover.values().any(|hits| hits.keys().any(|e| nodes.get(*e).is_ok()));
    let dragging = buttons.pressed(MouseButton::Right) || buttons.pressed(MouseButton::Middle);
    if dragging {
        if let (Some(c), Some(prev), Ok((_, window))) = (cursor, *last_cursor, windows.single()) {
            let world_per_px = (LENS_VIEW_HEIGHT / lens_cam.zoom) / window.height().max(1.0);
            let d = c - prev;
            lens_cam.pan += Vec2::new(-d.x, d.y) * world_per_px;
        }
    }
    *last_cursor = cursor;
    let dt = time.delta_secs();
    let speed = 14.0 / lens_cam.zoom * dt;
    let mut dir = Vec2::ZERO;
    // Typing in the process search box must not pan or zoom the lens.
    let main_focused = windows.iter().any(|(_, w)| w.focused);
    let typing = player_firm.search_typing() || (player_firm.detached && !main_focused);
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        dir.x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        dir.x += 1.0;
    }
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        dir.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        dir.y -= 1.0;
    }
    if !typing {
        lens_cam.pan += dir * speed;
    }
    let mut zoom_steps = 0.0;
    if !over_ui {
        zoom_steps += wheel_delta;
    }
    if !typing && (keys.just_pressed(KeyCode::Equal) || keys.just_pressed(KeyCode::NumpadAdd)) {
        zoom_steps += 1.0;
    }
    if !typing && (keys.just_pressed(KeyCode::Minus) || keys.just_pressed(KeyCode::NumpadSubtract)) {
        zoom_steps -= 1.0;
    }
    if zoom_steps != 0.0 {
        lens_cam.zoom = (lens_cam.zoom * 1.12f32.powf(zoom_steps)).clamp(0.3, 6.0);
    }
    lens_cam.pan = lens_cam.pan.clamp(Vec2::splat(-40.0), Vec2::splat(40.0));
}


/// Whether the Home Hex board (and its sector labels) should be loaded:
/// on the title menu or Home Hex, through the blend into the Market Lens,
/// and never while Expanded Good Details covers the screen.
pub fn board_wanted(view: View, blend: f32, expanded: bool) -> bool {
    !expanded && (view == View::HomeHex || blend < 1.0)
}

/// Whether the Market Lens stage (boid batches, anchor marker, flock
/// labels) should be loaded: while the lens is the view, and through the
/// blend back to the Home Hex until the lens is hidden.
pub fn lens_wanted(view: View, blend: f32, expanded: bool) -> bool {
    !expanded && (view == View::MarketLens || blend > 0.5)
}

/// # Sync View Lifecycle
///
/// Despawns unfocused views so their entities stop costing hierarchy,
/// transform, and picking traversal, and respawns them from cached asset
/// handles when they are focused again. LensState (flock and boid
/// positions) lives in a resource, so the lens resumes where it left off.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_view_lifecycle(
    mut commands: Commands,
    view: Res<View>,
    blend: Res<CameraBlend>,
    screens: (
        Res<good_details::ExpandedDetails>,
        Res<tech_tree::TechTreeState>,
        Res<actor_summary::ActorSummaryState>,
        Option<Res<foreign_exchange::ForeignExchangeState>>,
        Option<Res<player_firm::PlayerFirmState>>,
    ),
    mode: Res<State<AppMode>>,
    board_cache: Option<Res<scene::BoardCache>>,
    lens_cache: Option<Res<lens::LensCache>>,
    actors: Option<Res<lens::ActorMeshes>>,
    board: Query<Entity, With<scene::BoardRoot>>,
    sector_labels: Query<(Entity, &UiText)>,
    lens_pieces: Query<Entity, (With<LensPiece>, Without<ChildOf>)>,
    actor_pieces: Query<Entity, (With<actor_summary::ActorPiece>, Without<ChildOf>)>,
    actor_batches: Query<(), With<actor_summary::ActorBatch>>,
) {
    let (expanded, tech_tree, actors_screen, foreign, player_firm) = screens;
    let playing = *mode.get() == AppMode::Playing;
    let actors_open = actors_screen.open && playing;
    let covered = expanded.is_open() || (tech_tree.open && playing) || actors_open || foreign.as_deref().is_some_and(|f| f.open && playing) || player_firm.as_deref().is_some_and(|p| p.open && playing && !p.detached);
    let want_board = board_wanted(*view, blend.0, covered);
    let board_live = !board.is_empty();
    if want_board && !board_live {
        if let Some(cache) = board_cache.as_deref() {
            scene::spawn_board_entities(&mut commands, cache, blend.0 > 0.5);
            spawn_sector_labels(&mut commands, blend.0 > 0.5);
        }
    } else if !want_board && board_live {
        for e in board.iter() {
            commands.entity(e).despawn();
        }
        for (e, kind) in sector_labels.iter() {
            if matches!(kind, UiText::SectorLabel(_)) {
                commands.entity(e).despawn();
            }
        }
    }

    let want_lens = lens_wanted(*view, blend.0, covered);
    let lens_live = !lens_pieces.is_empty();
    if want_lens && !lens_live {
        if let (Some(cache), Some(actors)) = (lens_cache.as_deref(), actors.as_deref()) {
            lens::spawn_lens_entities(&mut commands, cache, actors);
            spawn_flock_labels(&mut commands, blend.0 <= 0.5);
        }
    } else if !want_lens && lens_live {
        for e in lens_pieces.iter() {
            commands.entity(e).despawn();
        }
        for (e, kind) in sector_labels.iter() {
            if matches!(kind, UiText::FlockLabel(_)) {
                commands.entity(e).despawn();
            }
        }
    }

    // The Actor Summary stage: backdrop, instanced batches, labels, tooltip.
    let stage_live = !actor_batches.is_empty();
    if actors_open && !stage_live {
        if let (Some(cache), Some(actors)) = (lens_cache.as_deref(), actors.as_deref()) {
            actor_summary::spawn_actor_stage(&mut commands, cache, actors);
        }
    } else if !actors_open && !actor_pieces.is_empty() {
        for e in actor_pieces.iter() {
            commands.entity(e).despawn();
        }
    }
}

/// Shows the board or the lens depending on the blend, and hides UI roots
/// of the other mode.
#[allow(clippy::type_complexity)]
fn update_visibility(
    blend: Res<CameraBlend>,
    mode: Res<State<AppMode>>,
    mut board: Query<&mut Visibility, (With<BoardPiece>, Without<LensPiece>, Without<ModeRoot>)>,
    mut board_root: Query<&mut Visibility, (With<scene::BoardRoot>, Without<BoardPiece>, Without<LensPiece>, Without<ModeRoot>)>,
    mut lens_q: Query<&mut Visibility, (With<LensPiece>, Without<lens::AnchorMarker>, Without<BoardPiece>, Without<ModeRoot>)>,
    mut roots: Query<(&ModeRoot, &mut Visibility), (Without<BoardPiece>, Without<LensPiece>, Without<LensOnly>, Without<DetailBar>, Without<scene::BoardRoot>)>,
    mut lens_only: Query<(&mut Visibility, Option<&ModeRoot>), (With<LensOnly>, Without<GoodTooltip>, Without<BoardPiece>, Without<LensPiece>, Without<DetailBar>, Without<scene::BoardRoot>)>,
    mut sector_card: Query<&mut Visibility, (With<DetailBar>, Without<BoardPiece>, Without<LensPiece>, Without<LensOnly>, Without<scene::BoardRoot>)>,
    mut hovered_good: ResMut<lens::HoveredGood>,
    tech_tree: Res<tech_tree::TechTreeState>,
    actors_screen: Res<actor_summary::ActorSummaryState>,
    expanded: Option<Res<good_details::ExpandedDetails>>,
    foreign: Option<Res<foreign_exchange::ForeignExchangeState>>,
    player_firm: Option<Res<player_firm::PlayerFirmState>>,
) {
    // Full-screen views cover the lens, so its controls hide under them.
    let lens_covered = expanded.as_deref().is_some_and(|e| e.is_open()) || foreign.as_deref().is_some_and(|f| f.open) || player_firm.as_deref().is_some_and(|p| p.open && !p.detached);
    let lens_on = blend.0 > 0.5 && !tech_tree.open && !actors_screen.open;
    if !lens_on && hovered_good.0.is_some() {
        hovered_good.0 = None;
    }
    for (mut v, root) in lens_only.iter_mut() {
        // Flock labels manage their own visibility in refresh_lens_ui, and the
        // hover tooltip (GoodTooltip) and the anchor marker (AnchorMarker) are
        // owned solely by refresh_lens_ui / update_anchor_marker.
        if root.is_some() {
            let want = if lens_on && !lens_covered && root.is_some_and(|r| r.0 == *mode.get()) { Visibility::Inherited } else { Visibility::Hidden };
            set_vis(&mut v, want);
        }
    }
    for mut v in sector_card.iter_mut() {
        set_vis(&mut v, if *mode.get() == AppMode::Playing { Visibility::Inherited } else { Visibility::Hidden });
    }
    for mut v in board.iter_mut() {
        set_vis(&mut v, if lens_on { Visibility::Hidden } else { Visibility::Inherited });
    }
    for mut v in board_root.iter_mut() {
        set_vis(&mut v, if lens_on { Visibility::Hidden } else { Visibility::Inherited });
    }
    for mut v in lens_q.iter_mut() {
        set_vis(&mut v, if lens_on { Visibility::Inherited } else { Visibility::Hidden });
    }
    for (root, mut v) in roots.iter_mut() {
        set_vis(&mut v, if root.0 == *mode.get() { Visibility::Inherited } else { Visibility::Hidden });
    }
}

/// Applies the mood to paper, clear color, ambient light, and smoke color.
#[allow(clippy::type_complexity)]
fn apply_mood(
    mood: Res<MoodState>,
    mut clear: ResMut<ClearColor>,
    mut prints: Query<(&PrintColor, &MeshMaterial3d<StandardMaterial>)>,
    plates: Query<&MeshMaterial3d<StandardMaterial>, With<PlateArt>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut ambient: Query<&mut AmbientLight, With<MainCamera>>,
    smoke: Query<&MeshMaterial3d<StandardMaterial>, With<SmokePuff>>,
    cache: Option<Res<scene::BoardCache>>,
    mut last: Local<Option<Mood>>,
) {
    if *last == Some(mood.0) {
        return;
    }
    *last = Some(mood.0);
    clear.0 = mood.0.paper();
    for (c, mat) in prints.iter_mut() {
        if let Some(mut m) = materials.get_mut(&mat.0) {
            m.base_color = mood.0.tint(hex(c.0));
        }
    }
    for mat in plates.iter() {
        if let Some(mut m) = materials.get_mut(&mat.0) {
            m.base_color = mood.0.tint(Color::WHITE);
        }
    }
    for mut a in ambient.iter_mut() {
        a.brightness = mood.0.ambient();
        a.color = mood.0.fog();
    }
    // Cached board materials follow the mood even while the board is unloaded.
    if let Some(cache) = cache.as_deref() {
        if let Some(mut m) = materials.get_mut(&cache.ground_mat) {
            m.base_color = mood.0.tint(hex(PAPER_SHADE));
        }
        for mat in cache.plate_mats.iter().chain([&cache.base_mat, &cache.sail_mat, &cache.ship_mat, &cache.smoke_mat]) {
            if let Some(mut m) = materials.get_mut(mat) {
                m.base_color = mood.0.tint(Color::WHITE);
            }
        }
    }
    let (smoke_color, _) = mood.0.smoke();
    for mat in smoke.iter() {
        if let Some(mut m) = materials.get_mut(&mat.0) {
            m.base_color = smoke_color;
        }
    }
}

// ---------- UI refresh ----------

/// Everything refresh_ui displays, so it can skip frames where none of it changed.
#[derive(PartialEq)]
struct UiRefreshKey {
    day: u64,
    treasury: u64,
    pops: usize,
    firms: usize,
    example: String,
    currency: String,
    paused: bool,
    speed: u32,
    sector: Option<Sector>,
    view: View,
    mood: Mood,
    flows: bool,
    auctions: bool,
    lens_labels: bool,
}

#[allow(clippy::type_complexity)]
fn refresh_ui(
    snapshot: Res<SimSnapshot>,
    bridge: Res<ThreadedSim>,
    selection: Res<Selection>,
    view: Res<View>,
    mood: Res<MoodState>,
    flows: Res<FlowVisible>,
    mut texts: Query<(&UiText, &mut Text)>,
    mut buttons: Query<(&UiAction, &Children)>,
    mut button_texts: Query<&mut Text, Without<UiText>>,
    mut inspect: Query<(&UiAction, &mut Node), Without<UiText>>,
    mut speed_buttons: Query<(&UiAction, &mut BackgroundColor)>,
    goods_view: Res<lens::LensGoodsView>,
    lens_labels: Res<lens::LensLabelsOn>,
    mut last: Local<Option<UiRefreshKey>>,
) {
    // poll_sim borrows the bridge mutably every frame, so compare the
    // values themselves instead of change ticks.
    let key = UiRefreshKey {
        day: snapshot.day,
        treasury: snapshot.treasury.to_bits(),
        pops: snapshot.pops,
        firms: snapshot.firms,
        example: snapshot.example_name.clone(),
        currency: snapshot.currency_name.clone(),
        paused: bridge.paused,
        speed: bridge.speed.to_bits(),
        sector: selection.sector,
        view: *view,
        mood: mood.0,
        flows: flows.0,
        auctions: *goods_view == lens::LensGoodsView::Auctions,
        lens_labels: lens_labels.0,
    };
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    let run_word = if bridge.paused { "paused" } else { "running" };
    for (kind, mut t) in texts.iter_mut() {
        let s = match kind {
            UiText::TopDay => format!("Day {}", snapshot.day),
            UiText::TopSummary => format!(
                "Treasury {:.0} {}  |  Pops {}  |  Firms {}",
                snapshot.treasury, snapshot.currency_name, snapshot.pops, snapshot.firms
            ),
            UiText::BgStatus => format!("{} - Day {} - {}", snapshot.example_name, snapshot.day, run_word),
            UiText::Breadcrumb => if *view == View::MarketLens { ">".into() } else { "".into() },
            _ => continue,
        };
        if t.0 != s {
            t.0 = s;
        }
    }
    for (action, children) in buttons.iter_mut() {
        let label = match action {
            UiAction::PlayPause | UiAction::BgPlayPause => Some(if bridge.paused { "Play" } else { "Pause" }.to_string()),
            UiAction::CycleMood => Some(format!("Mood: {}", mood.0.name())),
            UiAction::ToggleFlows => Some(format!("Flows: {}", if flows.0 { "On" } else { "Off" })),
            UiAction::ToggleLensLabels => Some(if lens_labels.0 { "Labels: On" } else { "Labels: Off" }.to_string()),
            _ => None,
        };
        if let Some(label) = label {
            for c in children.iter() {
                if let Ok(mut t) = button_texts.get_mut(c) {
                    if t.0 != label {
                        t.0 = label.clone();
                    }
                }
            }
        }
    }
    for (action, mut bg) in speed_buttons.iter_mut() {
        if let UiAction::Speed(hundredths) = *action {
            let active = (bridge.speed * 100.0 - hundredths as f32).abs() < 0.5;
            let want = hex(if active { 0xF1DFA8 } else { CREAM });
            if bg.0 != want {
                bg.0 = want;
            }
        }
    }
    for (action, mut node) in inspect.iter_mut() {
        if *action == UiAction::InspectLens {
            let want = if selection.sector == Some(Sector::Market) && *view == View::HomeHex { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
    }
    // Highlight the active Goods / Auctions choice and Lens Labels toggle.
    for (action, mut bg) in speed_buttons.iter_mut() {
        match *action {
            UiAction::LensGoods(auctions) => {
                let active = auctions == (*goods_view == lens::LensGoodsView::Auctions);
                let want = hex(if active { 0xF1DFA8 } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            UiAction::ToggleLensLabels => {
                let want = hex(if lens_labels.0 { 0xF1DFA8 } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            _ => {}
        }
    }
    let _ = UiAction::Speed(100);
    let _ = UiText::PlayPause;
    let _ = UiText::Speed;
    let _ = UiText::Mood;
    let _ = UiText::Flows;
    let _ = TERRACOTTA;
}

/// Rolling frame-time accumulator for the FPS readout.
#[derive(Default)]
struct FpsWindow {
    secs: f32,
    frames: u32,
}

/// # Update FPS
///
/// Shows a subtle rolling-average frame rate in the top bar, rewritten at
/// most every half second so it never churns text or layout per frame.
fn update_fps(time: Res<Time>, mut window: Local<FpsWindow>, mut texts: Query<(&UiText, &mut Text)>) {
    window.secs += time.delta_secs();
    window.frames += 1;
    if window.secs < 0.5 {
        return;
    }
    let fps = window.frames as f32 / window.secs.max(1e-6);
    *window = FpsWindow::default();
    let label = format!("{fps:.0} fps");
    for (kind, mut t) in texts.iter_mut() {
        if *kind == UiText::Fps && t.0 != label {
            t.0 = label.clone();
        }
    }
}

/// # Label Half Width
///
/// Rough half width of a sector label in pixels, to center it.
fn label_half_width(sector: Sector) -> f32 {
    sector.name().len() as f32 * 3.6
}

/// Moves an absolutely positioned label with UiTransform (post-layout),
/// only when it moved more than a quarter pixel, so steady frames never
/// dirty the UI.
pub(crate) fn move_label(tf: &mut UiTransform, x: f32, y: f32) {
    let (cx, cy) = match (tf.translation.x, tf.translation.y) {
        (Val::Px(cx), Val::Px(cy)) => (cx, cy),
        _ => (f32::NAN, f32::NAN),
    };
    if !((cx - x).abs() <= 0.25 && (cy - y).abs() <= 0.25) {
        tf.translation = Val2::px(x, y);
    }
}

fn set_vis(vis: &mut Visibility, want: Visibility) {
    if *vis != want {
        *vis = want;
    }
}

/// Places sector name labels over their sectors on screen. Skipped while
/// the Market Lens is shown (the labels are hidden then), and positions
/// move through UiTransform so label motion never re-runs UI layout.
fn place_labels(
    cameras: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    blend: Res<CameraBlend>,
    mut labels: Query<(&UiText, &mut UiTransform, &mut Visibility), With<UiText>>,
) {
    let Ok((camera, cam_tf)) = cameras.single() else { return };
    let lens_on = blend.0 > 0.5;
    for (kind, mut tf, mut vis) in labels.iter_mut() {
        let UiText::SectorLabel(sector) = kind else { continue };
        if lens_on {
            set_vis(&mut vis, Visibility::Hidden);
            continue;
        }
        // Label anchor per sector, placed clear of the buildings.
        let c = match sector {
            Sector::Government => Vec2::new(0.0, -8.3),
            Sector::Market => Vec2::new(0.0, 2.9),
            Sector::Firms => Vec2::new(-7.4, 3.6),
            Sector::Pops => Vec2::new(5.2, 3.4),
            Sector::Player => Vec2::new(0.0, 8.6),
            Sector::Harbor => Vec2::new(0.0, -16.4),
            Sector::Extraction => Vec2::new(-12.6, 6.4),
            Sector::Agriculture => Vec2::new(12.6, 6.4),
        };
        let world = Vec3::new(c.x, 0.3, c.y);
        match camera.world_to_viewport(cam_tf, world) {
            Ok(p) => {
                move_label(&mut tf, p.x - label_half_width(*sector), p.y);
                set_vis(&mut vis, Visibility::Inherited);
            }
            Err(_) => set_vis(&mut vis, Visibility::Hidden),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::{load_example, EXAMPLES};
    use crate::sim_bridge::SimBridge;

    #[test]
    fn examples_load_and_differ() {
        let mut days = Vec::new();
        for i in 0..EXAMPLES.len() {
            let mut state = load_example(i).unwrap_or_else(|e| panic!("example {i}: {e}"));
            for _ in 0..20 {
                state.advance_turn();
            }
            let snap = SimSnapshot::capture(&state, EXAMPLES[i].name, None);
            assert_eq!(snap.day, 20);
            assert!(snap.pops > 0, "example {i} has pops");
            days.push((snap.pops, snap.firms, snap.market_volume, snap.households));
        }
        assert_ne!(days[0], days[1], "different seeds should diverge");
    }

    #[test]
    fn snapshot_reports_sectors_and_goods() {
        let mut state = load_example(0).unwrap();
        for _ in 0..10 {
            state.advance_turn();
        }
        let snap = SimSnapshot::capture(&state, "Market Town", None);
        assert_eq!(snap.sectors.len(), Sector::ALL.len());
        assert!(snap.households > 0.0);
        assert!(!snap.top_goods.is_empty(), "some goods traded by day 10");
        for pair in snap.top_goods.windows(2) {
            assert!(pair[0].volume >= pair[1].volume);
        }
        assert!(snap.sector(Sector::Firms).lines.iter().any(|l| l.starts_with("Firms:")));
    }

    #[test]
    fn commands_control_clock_and_worlds() {
        let mut bridge = SimBridge::new(0, true);
        bridge.send(SimCommand::StepOnce);
        bridge.apply();
        assert_eq!(bridge.state.turn, 1);
        assert_eq!(bridge.tick(10.0), 0, "paused clock does not run");
        bridge.send(SimCommand::SetPaused(false));
        bridge.send(SimCommand::SetSpeed(5.0));
        bridge.apply();
        assert_eq!(bridge.speed, 5.0);
        assert!(bridge.tick(1.0) > 0);
        bridge.send(SimCommand::SwitchExample(2));
        assert!(bridge.apply());
        assert_eq!(bridge.example, 2);
        assert_eq!(bridge.state.turn, 0);
        let turn_before = {
            bridge.send(SimCommand::StepOnce);
            bridge.apply();
            bridge.state.turn
        };
        // Jumping in keeps the live world: nothing resets it.
        assert_eq!(bridge.state.turn, turn_before);
        bridge.send(SimCommand::Reset);
        bridge.apply();
        assert_eq!(bridge.state.turn, 0);
        assert_eq!(bridge.example, 2);
        bridge.send(SimCommand::NewGame(1));
        bridge.apply();
        assert_eq!(bridge.example, 1);
        assert!(!bridge.paused);
    }

    #[test]
    fn stub_commands_are_recorded_not_applied() {
        let mut bridge = SimBridge::new(0, true);
        bridge.send(SimCommand::Debug(sim_bridge::DebugCommand::RunDays(5)));
        bridge.apply();
        assert_eq!(bridge.deferred.len(), 1);
        assert_eq!(bridge.state.turn, 0);
    }

    #[test]
    fn jump_in_and_player_commands_apply_while_paused() {
        let mut bridge = SimBridge::new(0, true);
        bridge.send(SimCommand::StepOnce);
        bridge.apply();
        assert!(bridge.state.player_firm.is_none(), "client ticks should not auto-seed on day 1");
        bridge.send(SimCommand::JumpIn);
        bridge.apply();
        let firm_id = bridge.state.player_firm.expect("JumpIn should seed a player firm");
        let before = bridge.state.actors.firms[&firm_id].econ_modules.len();
        bridge.send(SimCommand::Player(sim_bridge::PlayerAction::AddModule {
            firm_id,
            kind: simpler_economy::game::econ_module::EconomicModuleKind::DomesticMerchant,
            process: None,
        }));
        bridge.apply();
        assert_eq!(bridge.state.actors.firms[&firm_id].econ_modules.len(), before + 1);
        assert!(bridge.paused, "command applied while paused without unpausing");
    }

    #[test]
    fn hidden_popout_toggle_and_unhide_behavior() {
        let mut popout = HiddenPopoutOpen::default();
        assert!(!popout.0, "pop-out starts closed");
        popout.toggle();
        assert!(popout.0, "corner button opens the pop-out");
        popout.toggle();
        assert!(!popout.0, "corner button closes it again");

        let mut hidden = lens::HiddenGoods::default();
        hidden.hide(3);
        hidden.hide(5);
        // Clicking a pop-out row shows that good again.
        hidden.show(3);
        assert!(!hidden.is_hidden(3));
        assert!(hidden.is_hidden(5), "other hidden goods stay hidden");
        hidden.hide(3);
        hidden.show_all();
        assert!(hidden.goods.is_empty(), "Show All unhides everything");
    }

    #[test]
    fn help_menu_toggle_state() {
        let mut help = HelpOpen::default();
        assert!(!help.0, "help starts closed");
        help.toggle();
        assert!(help.0, "? button or / opens help");
        help.toggle();
        assert!(!help.0, "pressing again closes help");
        help.toggle();
        help.close();
        assert!(!help.0, "Close or Esc closes help");
        assert!(HELP_CONTROLS.iter().any(|(c, _)| c.contains("Double right-click")));
    }
}

#[cfg(test)]
mod view_lifecycle_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(View::HomeHex);
        world.insert_resource(CameraBlend(0.0));
        world.insert_resource(good_details::ExpandedDetails::default());
        world.insert_resource(tech_tree::TechTreeState::default());
        world.insert_resource(actor_summary::ActorSummaryState::default());
        world.insert_resource(State::new(AppMode::Playing));
        world.insert_resource(scene::BoardCache {
            quad: default(),
            ground_mesh: default(),
            ground_mat: default(),
            base_mat: default(),
            plate_mats: vec![default(); 8],
            sail_mat: default(),
            ship_mat: default(),
            smoke_mat: default(),
            flow_mesh: default(),
            flow_mat: default(),
            ring_mesh: default(),
            ring_mat: default(),
            images: Vec::new(),
        });
        world.insert_resource(lens::LensCache {
            backdrop_mesh: default(),
            backdrop_mat: default(),
            anchor_ring: default(),
            anchor_dot: default(),
            anchor_ink: default(),
            anchor_paper: default(),
        });
        world.insert_resource(lens::ActorMeshes { meshes: default() });
        world.run_system_once(|mut commands: Commands, cache: Res<scene::BoardCache>| {
            scene::spawn_board_entities(&mut commands, &cache, false);
            spawn_sector_labels(&mut commands, false);
        }).unwrap();
        world
    }

    fn count<C: Component>(world: &mut World) -> usize {
        world.query_filtered::<Entity, With<C>>().iter(world).count()
    }

    fn labels(world: &mut World, flock: bool) -> usize {
        world
            .query::<&UiText>()
            .iter(world)
            .filter(|t| if flock { matches!(t, UiText::FlockLabel(_)) } else { matches!(t, UiText::SectorLabel(_)) })
            .count()
    }

    fn sync(world: &mut World) {
        world.run_system_once(sync_view_lifecycle).unwrap();
    }

    #[test]
    fn unfocused_views_unload_and_respawn_on_focus() {
        let mut w = world();
        assert_eq!(count::<scene::BoardRoot>(&mut w), 1);
        let board_pieces = count::<BoardPiece>(&mut w);
        assert!(board_pieces > 10, "board pieces spawned: {board_pieces}");
        assert_eq!(labels(&mut w, false), Sector::ALL.len());
        assert_eq!(count::<LensPiece>(&mut w), 0, "lens starts unloaded on the Home Hex");

        // Into the Market Lens: during the blend both are loaded.
        *w.resource_mut::<View>() = View::MarketLens;
        w.resource_mut::<CameraBlend>().0 = 0.3;
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 1, "board stays through the blend");
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10, "five shape batches + five outline batches");
        assert_eq!(count::<lens::AnchorMarker>(&mut w), 1);
        assert_eq!(labels(&mut w, true), lens::MAX_FLOCKS);

        // Blend finished: the board and its labels unload.
        w.resource_mut::<CameraBlend>().0 = 1.0;
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 0);
        assert_eq!(count::<BoardPiece>(&mut w), 0, "board children despawn with the root");
        assert_eq!(labels(&mut w, false), 0);
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10);
        sync(&mut w);
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10, "no duplicate respawn");

        // Expanded Good Details from the lens: the lens unloads too.
        w.resource_mut::<good_details::ExpandedDetails>().good = Some(1);
        sync(&mut w);
        assert_eq!(count::<LensPiece>(&mut w), 0);
        assert_eq!(labels(&mut w, true), 0);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 0);

        // Back to the lens.
        w.resource_mut::<good_details::ExpandedDetails>().good = None;
        sync(&mut w);
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 0);

        // Back to the Home Hex: board respawns at once, lens stays through the blend.
        *w.resource_mut::<View>() = View::HomeHex;
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 1);
        assert_eq!(count::<BoardPiece>(&mut w), board_pieces, "same board respawned from cached handles");
        assert_eq!(labels(&mut w, false), Sector::ALL.len());
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10, "lens stays until the blend hides it");
        w.resource_mut::<CameraBlend>().0 = 0.4;
        sync(&mut w);
        assert_eq!(count::<LensPiece>(&mut w), 0);
        assert_eq!(labels(&mut w, true), 0);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 1);
    }

    #[test]
    fn tech_tree_unloads_home_and_lens_and_restores_them() {
        let mut w = world();
        let board_pieces = count::<BoardPiece>(&mut w);
        w.resource_mut::<tech_tree::TechTreeState>().open = true;
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 0, "Home Hex unloads while the Tech Tree is open");
        assert_eq!(labels(&mut w, false), 0);

        w.resource_mut::<tech_tree::TechTreeState>().open = false;
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 1);
        assert_eq!(count::<BoardPiece>(&mut w), board_pieces);

        // From the Market Lens.
        *w.resource_mut::<View>() = View::MarketLens;
        w.resource_mut::<CameraBlend>().0 = 1.0;
        sync(&mut w);
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10);
        w.resource_mut::<tech_tree::TechTreeState>().open = true;
        sync(&mut w);
        assert_eq!(count::<LensPiece>(&mut w), 0, "Market Lens unloads while the Tech Tree is open");
        assert_eq!(labels(&mut w, true), 0);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 0);
        w.resource_mut::<tech_tree::TechTreeState>().open = false;
        sync(&mut w);
        assert_eq!(count::<boid_instances::BoidBatch>(&mut w), 10);
        assert_eq!(labels(&mut w, true), lens::MAX_FLOCKS);
    }

    #[test]
    fn expanded_details_from_home_unloads_the_board() {
        let mut w = world();
        w.resource_mut::<good_details::ExpandedDetails>().good = Some(2);
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 0);
        assert_eq!(count::<LensPiece>(&mut w), 0);
        w.resource_mut::<good_details::ExpandedDetails>().good = None;
        sync(&mut w);
        assert_eq!(count::<scene::BoardRoot>(&mut w), 1);
    }
}

/// # On Stock Button
///
/// Opens, closes, sorts, selects, stars, searches, and filters on the
/// Stock Market screen, and searches and filters on the Foreign Exchange
/// screen.
#[allow(clippy::too_many_arguments)]
fn on_stock_button(
    activate: On<bevy::picking::events::PointerPress>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    mode: Res<State<AppMode>>,
    mut stock: ResMut<stock_market::StockMarketState>,
    mut focus: ResMut<stock_market::SearchFocus>,
    mut prefs: ResMut<lens::GoodPrefs>,
    mut foreign: ResMut<foreign_exchange::ForeignExchangeState>,
    mut player_firm: ResMut<player_firm::PlayerFirmState>,
    mut tech_tree: ResMut<tech_tree::TechTreeState>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    snapshot: Res<SimSnapshot>,
    mut bridge: ResMut<ThreadedSim>,
) {
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    // A global observer runs once per step of the bubble from a clicked
    // label up through its button. Act only on the original target, so one
    // click is one action.
    if activate.original_event_target() != activate.entity {
        return;
    }
    let mut entity = activate.entity;
    loop {
        if actions.get(entity).is_ok() {
            break;
        }
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    let Ok(action) = actions.get(entity) else { return };
    let close_others = |foreign: &mut foreign_exchange::ForeignExchangeState,
                        player_firm: &mut player_firm::PlayerFirmState,
                        tech_tree: &mut tech_tree::TechTreeState,
                        actors_screen: &mut actor_summary::ActorSummaryState,
                        expanded: &mut good_details::ExpandedDetails,
                        bridge: &mut ThreadedSim| {
        foreign.close();
        if !player_firm.detached {
            player_firm.close();
        }
        tech_tree.open = false;
        actors_screen.open = false;
        if expanded.is_open() {
            expanded.good = None;
            bridge.send(SimCommand::InspectGood(None));
        }
    };
    match *action {
        UiAction::ToggleStock => {
            focus.0 = stock_market::SearchTarget::None;
            if stock.open {
                stock.close();
            } else if *mode.get() == AppMode::Playing {
                stock.open_screen();
                close_others(&mut foreign, &mut player_firm, &mut tech_tree, &mut actors_screen, &mut expanded, &mut bridge);
            }
        }
        UiAction::CloseStock => {
            stock.close();
            focus.0 = stock_market::SearchTarget::None;
        }
        UiAction::StockSort(col) => stock.toggle_sort(col),
        UiAction::StockFirm(firm) => stock.selected = Some(firm),
        UiAction::StockToggleUnlisted => stock.unlisted_open = !stock.unlisted_open,
        UiAction::StockTab(overview) => {
            stock.overview = overview;
            focus.0 = stock_market::SearchTarget::None;
        }
        UiAction::StockOverviewFirm(firm) => {
            if let Some(row) = snapshot.stock.as_ref().and_then(|s| s.rows.iter().find(|r| r.firm == firm)) {
                stock.select_from_overview(row, &prefs.favorites);
            }
        }
        UiAction::StockStarSlot(i) => {
            if let Some(s) = snapshot.stock.as_ref() {
                let lines = stock_market::listing_lines(&s.rows, &stock, &prefs.favorites);
                if let Some(stock_market::ListingLine::Row(r)) = lines.get(i) {
                    if !prefs.favorites.remove(&r.share_good) {
                        prefs.favorites.insert(r.share_good);
                    }
                }
            }
        }
        UiAction::StockSearchFocus => focus.0 = stock_market::SearchTarget::Stock,
        UiAction::StockToggleMine => stock.filter.held_by_me = !stock.filter.held_by_me,
        UiAction::StockToggleFavorites => stock.filter.favorites_only = !stock.filter.favorites_only,
        UiAction::StockCycleOwner => {
            let (owners, _) = snapshot.stock.as_ref().map(|s| stock_market::distinct_values(&s.rows)).unwrap_or_default();
            stock.cycle_owner_type(&owners);
        }
        UiAction::StockCycleSector => {
            let (_, sectors) = snapshot.stock.as_ref().map(|s| stock_market::distinct_values(&s.rows)).unwrap_or_default();
            stock.cycle_sector(&sectors);
        }
        UiAction::StockCycleCap => stock.cycle_cap(),
        UiAction::StockCycleYield => stock.cycle_yield(),
        UiAction::StockClearFilters => stock.clear_filters(),
        UiAction::StockHolder(key) => {
            // Open the holder's details in the Actor Summary, leaving the
            // Stock Market screen.
            stock.close();
            focus.0 = stock_market::SearchTarget::None;
            actors_screen.selected = Some(key);
            actors_screen.open = true;
            tech_tree.open = false;
            foreign.close();
            if expanded.is_open() {
                expanded.good = None;
                bridge.send(SimCommand::InspectGood(None));
            }
        }
        UiAction::ForeignSearchFocus => focus.0 = stock_market::SearchTarget::Foreign,
        UiAction::ForeignToggleImported => foreign.filter.imported = !foreign.filter.imported,
        UiAction::ForeignToggleExported => foreign.filter.exported = !foreign.filter.exported,
        UiAction::ForeignCycleVolume => foreign.cycle_volume(),
        UiAction::ForeignClearFilters => foreign.clear_filters(),
        UiAction::ToggleForeign | UiAction::CloseForeign | UiAction::TogglePlayerFirm | UiAction::CrumbHex | UiAction::CrumbLens | UiAction::MainMenu | UiAction::ToggleTechTree | UiAction::ToggleActors => {
            if stock.open {
                stock.close();
            }
            if matches!(*action, UiAction::CloseForeign | UiAction::ToggleForeign) || focus.0 == stock_market::SearchTarget::Foreign {
                focus.0 = stock_market::SearchTarget::None;
            }
        }
        _ => {
            if focus.0 != stock_market::SearchTarget::None && !matches!(*action, UiAction::StockSearchFocus) {
                // Any other click leaves the search box.
                focus.0 = stock_market::SearchTarget::None;
            }
        }
    }
}

fn on_finance_button(
    activate: On<bevy::picking::events::PointerPress>,
    mut press_guard: ResMut<crate::ButtonPressGuard>,
    frame: Res<bevy::diagnostic::FrameCount>,
    actions: Query<&UiAction>,
    parents: Query<&ChildOf>,
    mode: Res<State<AppMode>>,
    mut finance: ResMut<finance::FinanceState>,
    mut stock: ResMut<stock_market::StockMarketState>,
    mut foreign: ResMut<foreign_exchange::ForeignExchangeState>,
    mut player_firm: ResMut<player_firm::PlayerFirmState>,
    mut tech_tree: ResMut<tech_tree::TechTreeState>,
    mut actors_screen: ResMut<actor_summary::ActorSummaryState>,
    mut expanded: ResMut<good_details::ExpandedDetails>,
    mut bridge: ResMut<ThreadedSim>,
    snapshot: Res<SimSnapshot>,
    time: Res<Time>,
) {
    if activate.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    // A global observer runs once per step of the bubble from a clicked
    // label up through its button. Act only on the original target, so one
    // click is one action.
    if activate.original_event_target() != activate.entity {
        return;
    }
    let mut entity = activate.entity;
    loop {
        if actions.get(entity).is_ok() {
            break;
        }
        match parents.get(entity) {
            Ok(p) => entity = p.parent(),
            Err(_) => return,
        }
    }
    let Ok(action) = actions.get(entity) else { return };
    if !press_guard.accept(activate.pointer.id, frame.0) {
        return;
    }
    let chosen_bank = snapshot.finance.as_ref().and_then(|f| finance::selected_bank(f, &finance))
        .filter(|b| b.condition != finance_bank_data::BankStatus::Closed)
        .map(|b| (b.firm, b.is_checking));
    if !matches!(*action, UiAction::FinanceSearchFocus) && finance.search_focus {
        finance.search_focus = false;
    }
    let chosen_bank = || chosen_bank;
    match *action {
        UiAction::FinanceToggleMode => {
            let manual = !snapshot.finance.as_ref().is_some_and(|f| f.manual);
            bridge.send(SimCommand::Player(player_firm_data::PlayerAction::SetPlayerBankingMode { manual }));
        }
        UiAction::FinanceSelect(bank_id, is_checking) => {
            if let Some(row) = snapshot.finance.as_ref().and_then(|f| f.banks.iter().find(|b| b.firm == bank_id && b.is_checking == is_checking)) {
                finance.selected = Some(bank_id);
                finance.selected_checking = is_checking;
                if row.condition != finance_bank_data::BankStatus::Closed {
                    if is_checking {
                        bridge.send(SimCommand::Player(player_firm_data::PlayerAction::ChooseCheckingBank { bank_id }));
                    } else {
                        bridge.send(SimCommand::Player(player_firm_data::PlayerAction::ChooseSavingsBank { bank_id }));
                    }
                }
                let now = time.elapsed_secs_f64();
                let double = finance.last_row_click.is_some_and(|(id, at)| id == bank_id && now - at <= finance::BANK_DOUBLE_CLICK_SECS);
                if double {
                    finance.tab = finance::FinanceTab::Charts;
                    finance.last_row_click = None;
                } else {
                    finance.last_row_click = Some((bank_id, now));
                }
            }
        }
        UiAction::FinanceKind(k) => finance.kind_filter = k,
        UiAction::FinanceSort(col) => finance.toggle_sort(col),
        UiAction::FinanceStatus(i) => {
            finance.status = match i {
                1 => Some(finance_bank_data::BankStatus::Healthy),
                2 => Some(finance_bank_data::BankStatus::Troubled),
                3 => Some(finance_bank_data::BankStatus::Closing),
                4 => Some(finance_bank_data::BankStatus::Closed),
                _ => None,
            };
        }
        UiAction::FinanceSearchFocus => finance.search_focus = true,
        UiAction::FinanceClear => {
            finance.search.clear();
            finance.status = None;
            finance.kind_filter = 0;
        }
        UiAction::FinanceTab(i) => {
            finance.tab = match i {
                1 => finance::FinanceTab::Charts,
                2 => finance::FinanceTab::Overview,
                _ => finance::FinanceTab::Banks,
            };
        }
        UiAction::FinanceDepositPop => {
            if let Some((bank_id, is_checking)) = chosen_bank() {
                let act = if is_checking {
                    player_firm_data::PlayerAction::PlayerCheckingDeposit { firm_actor: false, bank_id, share: 0.5 }
                } else {
                    player_firm_data::PlayerAction::PlayerDeposit { firm_actor: false, bank_id, share: 0.5 }
                };
                bridge.send(SimCommand::Player(act));
            }
        }
        UiAction::FinanceDepositFirm => {
            if let Some((bank_id, is_checking)) = chosen_bank() {
                let act = if is_checking {
                    player_firm_data::PlayerAction::PlayerCheckingDeposit { firm_actor: true, bank_id, share: 0.5 }
                } else {
                    player_firm_data::PlayerAction::PlayerDeposit { firm_actor: true, bank_id, share: 0.5 }
                };
                bridge.send(SimCommand::Player(act));
            }
        }
        UiAction::FinanceWithdrawPop => {
            if let Some((bank_id, is_checking)) = chosen_bank() {
                let act = if is_checking {
                    player_firm_data::PlayerAction::PlayerCheckingWithdraw { firm_actor: false, bank_id, share: 0.5 }
                } else {
                    player_firm_data::PlayerAction::PlayerWithdraw { firm_actor: false, bank_id, share: 0.5 }
                };
                bridge.send(SimCommand::Player(act));
            }
        }
        UiAction::FinanceWithdrawFirm => {
            if let Some((bank_id, is_checking)) = chosen_bank() {
                let act = if is_checking {
                    player_firm_data::PlayerAction::PlayerCheckingWithdraw { firm_actor: true, bank_id, share: 0.5 }
                } else {
                    player_firm_data::PlayerAction::PlayerWithdraw { firm_actor: true, bank_id, share: 0.5 }
                };
                bridge.send(SimCommand::Player(act));
            }
        }
        UiAction::FinanceBorrowPop => {
            if let Some((bank_id, is_checking)) = chosen_bank() {
                let act = if is_checking {
                    player_firm_data::PlayerAction::PlayerCheckingBorrow { firm_actor: false, bank_id, share: 0.25 }
                } else {
                    player_firm_data::PlayerAction::PlayerBorrow { firm_actor: false, bank_id, share: 0.25 }
                };
                bridge.send(SimCommand::Player(act));
            }
        }
        UiAction::FinanceRepayPop => {
            if let Some((bank_id, is_checking)) = chosen_bank() {
                let act = if is_checking {
                    player_firm_data::PlayerAction::PlayerCheckingRepay { firm_actor: false, bank_id, share: 0.5 }
                } else {
                    player_firm_data::PlayerAction::PlayerRepay { firm_actor: false, bank_id, share: 0.5 }
                };
                bridge.send(SimCommand::Player(act));
            }
        }
        UiAction::ToggleFinance => {
            if finance.open {
                finance.close();
            } else if *mode.get() == AppMode::Playing {
                finance.open_screen();
                stock.close();
                foreign.close();
                if !player_firm.detached {
                    player_firm.close();
                }
                tech_tree.open = false;
                actors_screen.open = false;
                if expanded.is_open() {
                    expanded.good = None;
                    bridge.send(SimCommand::InspectGood(None));
                }
            }
        }
        UiAction::CloseFinance => finance.close(),
        UiAction::ToggleStock
        | UiAction::ToggleForeign
        | UiAction::CloseForeign
        | UiAction::CloseStock
        | UiAction::TogglePlayerFirm
        | UiAction::CrumbHex
        | UiAction::CrumbLens
        | UiAction::MainMenu
        | UiAction::ToggleTechTree
        | UiAction::ToggleActors => {
            if finance.open {
                finance.close();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod button_press_tests {
    use super::*;

    /// # Press Guard Accepts One Press Per Frame
    ///
    /// A second delivery of the same pointer press in the same frame is
    /// ignored, and the next frame accepts a new press.
    #[test]
    fn press_guard_accepts_one_press_per_frame() {
        let mut guard = ButtonPressGuard::default();
        let pointer = bevy::picking::pointer::PointerId::Mouse;
        assert!(guard.accept(pointer, 4));
        assert!(!guard.accept(pointer, 4));
        assert!(guard.accept(pointer, 5));
    }
}

/// Dismissible banner for a simulation error that paused the clock.
#[derive(Component)]
struct SimErrorBanner(String);

/// Error text the player has dismissed, so the same error stays hidden.
#[derive(Resource, Default)]
struct DismissedSimError(Option<String>);

#[derive(Component)]
struct DismissSimError;

/// Shows `last_error` on the hub. The clock stays paused until the player resumes.
fn sync_sim_error_banner(
    mut commands: Commands,
    bridge: Res<sim_bridge::ThreadedSim>,
    snapshot: Res<sim_bridge::SimSnapshot>,
    mut dismissed: ResMut<DismissedSimError>,
    roots: Query<(Entity, &SimErrorBanner)>,
    cameras: Query<Entity, With<MainCamera>>,
    mode: Res<State<AppMode>>,
) {
    let error = bridge.last_error.as_ref().map(|text| {
        if text.starts_with("Day ") && text.contains(" error: ") {
            text.clone()
        } else {
            format!("Day {} error: {text}", snapshot.day)
        }
    });
    if error.is_none() && dismissed.0.is_some() {
        dismissed.0 = None;
    }
    let visible = error.filter(|text| *mode.get() == AppMode::Playing && dismissed.0.as_ref() != Some(text));
    let mut kept = false;
    for (root, banner) in &roots {
        if visible.as_ref() == Some(&banner.0) && !kept {
            kept = true;
        } else {
            commands.entity(root).despawn();
        }
    }
    if kept {
        return;
    }
    let (Some(text), Ok(camera)) = (visible, cameras.single()) else { return };
    commands
        .spawn((
            SimErrorBanner(text.clone()),
            bevy::ui::UiTargetCamera(camera),
            GlobalZIndex(50),
            Node {
                position_type: PositionType::Absolute,
                left: px(24),
                top: px(96),
                width: px(560),
                max_width: percent(70),
                padding: UiRect::all(px(12)),
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                border: UiRect::all(px(2)),
                ..default()
            },
            BackgroundColor(hex(0xF8DCD2)),
            BorderColor::all(hex(0x9E2F22)),
        ))
        .with_children(|p| {
            p.spawn(crate::report::label(text, 17.0, INK));
            p.spawn(crate::report::label(
                "The simulation paused because of this error. The day may be incomplete; starting a new game is the safest way to continue. Use Report to send this error.",
                14.0,
                INK,
            ));
            p.spawn((
                Button,
                DismissSimError,
                Node {
                    height: px(30),
                    align_self: AlignSelf::FlexStart,
                    padding: UiRect::horizontal(px(10)),
                    border: UiRect::all(px(1)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
                BorderColor::all(hex(INK)),
                BackgroundColor(hex(CREAM)),
            ))
            .with_child(crate::report::label("Dismiss", 14.0, INK));
        });
}

fn dismiss_sim_error_banner(
    press: On<bevy::picking::events::PointerPress>,
    buttons: Query<(), With<DismissSimError>>,
    parents: Query<&ChildOf>,
    banners: Query<&SimErrorBanner>,
    mut dismissed: ResMut<DismissedSimError>,
) {
    if press.original_event_target() != press.entity
        || press.button != bevy::picking::pointer::PointerButton::Primary
    {
        return;
    }
    let mut entity = press.entity;
    loop {
        if buttons.get(entity).is_ok() {
            if let Some(banner) = banners.iter().next() {
                dismissed.0 = Some(banner.0.clone());
            }
            return;
        }
        match parents.get(entity) {
            Ok(parent) => entity = parent.parent(),
            Err(_) => return,
        }
    }
}
