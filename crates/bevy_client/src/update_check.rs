//! # Update Check
//!
//! Looks for a newer public GitHub release in the background at startup and
//! shows a dismissible notice on the start screen.

use std::cmp::Ordering;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use bevy::prelude::*;
use bevy::ui_widgets::Button;
use serde::Deserialize;

use crate::palette::{hex, CREAM, INK};
use crate::{AppMode, MainCamera, ModeRoot};

const RELEASES_API: &str = "https://api.github.com/repos/JeremyDaug/SimplerEconomy/releases?per_page=100";
const REPOSITORY_URL: &str = "https://github.com/JeremyDaug/SimplerEconomy/";

/// A parsed release version. A stable version ranks above its prereleases.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl PartialOrd for Version {
    /// # Partial Comparison
    ///
    /// Takes another version and returns the semantic ordering.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    /// # Compare Versions
    ///
    /// Takes another version and compares numeric components, then prerelease
    /// identifiers. Returns their ordering.
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            }
        })
    }
}

impl std::fmt::Display for Version {
    /// # Format Version
    ///
    /// Writes this version to the given formatter and returns the result.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.core[0], self.core[1], self.core[2])?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

/// Fields read from a GitHub release.
#[derive(Debug, Deserialize)]
struct Release {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    draft: bool,
    html_url: String,
}

/// A newer release offered to the player.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AvailableUpdate {
    version: Version,
    url: String,
}

/// # Parse Version
///
/// Takes a release tag or title and returns the first three-part semantic
/// version embedded in it, or None if there is no valid version.
fn parse_version(text: &str) -> Option<Version> {
    let b = text.as_bytes();
    for start in 0..b.len() {
        if !b[start].is_ascii_digit() {
            continue;
        }
        if start > 0 && (b[start - 1].is_ascii_digit() || b[start - 1] == b'.') {
            continue;
        }
        let mut pos = start;
        let mut core = [0u64; 3];
        let mut valid = true;
        for (i, part) in core.iter_mut().enumerate() {
            let begin = pos;
            while pos < b.len() && b[pos].is_ascii_digit() {
                pos += 1;
            }
            let Ok(n) = text[begin..pos].parse::<u64>() else {
                valid = false;
                break;
            };
            *part = n;
            if i < 2 {
                if pos >= b.len() || b[pos] != b'.' {
                    valid = false;
                    break;
                }
                pos += 1;
            }
        }
        if !valid {
            continue;
        }
        if pos + 1 < b.len() && b[pos] == b'.' && b[pos + 1].is_ascii_digit() {
            continue;
        }
        let mut pre = Vec::new();
        if pos < b.len() && b[pos] == b'-' {
            let begin = pos + 1;
            let mut end = begin;
            while end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'.' || b[end] == b'-') {
                end += 1;
            }
            let suffix = &text[begin..end];
            if !suffix.is_empty() && !suffix.split('.').any(str::is_empty) {
                pre = suffix.split('.').map(str::to_string).collect();
            }
        }
        return Some(Version { core, pre });
    }
    None
}

/// # Is Repository URL
///
/// Takes a URL and returns whether it points inside this game's GitHub
/// repository over HTTPS.
pub(crate) fn is_repository_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(REPOSITORY_URL) else {
        return false;
    };
    if rest.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '"')) {
        return false;
    }
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let normalized = path.to_ascii_lowercase().replace("%2e", ".").replace("%2f", "/").replace("%5c", "/");
    !normalized.split('/').any(|part| part == "." || part == "..")
}

/// # Select Update
///
/// Takes GitHub releases JSON and the current game version. Skips drafts and
/// unsafe links, includes prereleases, and returns the highest release only
/// when it is newer than the current version.
fn select_update(json: &str, current: &str) -> Option<AvailableUpdate> {
    let releases: Vec<Release> = serde_json::from_str(json).ok()?;
    let current = parse_version(current)?;
    releases
        .into_iter()
        .filter(|r| !r.draft && is_repository_url(&r.html_url))
        .filter_map(|r| {
            let version = parse_version(&r.tag_name)
                .or_else(|| r.name.as_deref().and_then(parse_version))?;
            Some(AvailableUpdate { version, url: r.html_url })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
        .filter(|update| update.version > current)
}

/// # Current Version
///
/// Returns the game version from the version string used by the report form.
fn current_version() -> &'static str {
    crate::report::game_version().split_whitespace().next().unwrap_or("")
}

/// # Fetch Releases
///
/// Requests the public releases list with a short timeout and a User-Agent,
/// without credentials. Returns the response body or the request error.
fn fetch_releases() -> Result<String, ureq::Error> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .https_only(true)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    agent
        .get(RELEASES_API)
        .header("User-Agent", format!("SimplerEconomy/{}", current_version()))
        .header("Accept", "application/vnd.github+json")
        .call()?
        .body_mut()
        .read_to_string()
}

/// Background result and notice state.
#[derive(Resource, Default)]
struct UpdateState {
    receiver: Option<Mutex<mpsc::Receiver<AvailableUpdate>>>,
    update: Option<AvailableUpdate>,
    dismissed: bool,
}

/// Notice root on the start screen.
#[derive(Component)]
struct UpdateNotice;

/// Buttons on the update notice.
#[derive(Component, Clone, Copy)]
enum UpdateAction {
    Open,
    Dismiss,
}

/// Registers the startup update check.
pub(crate) struct UpdateCheckPlugin;

impl Plugin for UpdateCheckPlugin {
    /// # Build
    ///
    /// Takes the application and registers the startup check, notice systems,
    /// and button observer. Returns nothing.
    fn build(&self, app: &mut App) {
        app.init_resource::<UpdateState>()
            .add_systems(Startup, start_update_check)
            .add_systems(Update, sync_update_notice)
            .add_observer(on_update_click);
    }
}

/// # Start Update Check
///
/// Takes the update state and starts a detached background thread that checks
/// for a release. Returns immediately; thread and network failures are silent.
fn start_update_check(mut state: ResMut<UpdateState>) {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            if let Ok(json) = fetch_releases() {
                if let Some(update) = select_update(&json, current_version()) {
                    let _ = sender.send(update);
                }
            }
        });
    if spawned.is_ok() {
        state.receiver = Some(Mutex::new(receiver));
    }
}

/// # Notice Button
///
/// Takes a parent, caption, and action, and adds an Editorial button to the
/// update notice. Returns nothing.
fn notice_button(p: &mut ChildSpawnerCommands, caption: &str, action: UpdateAction) {
    p.spawn((
        Button,
        action,
        Node {
            height: px(32),
            padding: UiRect::horizontal(px(10)),
            border: UiRect::all(px(1)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(if matches!(action, UpdateAction::Open) { 0xF1DFA8 } else { CREAM })),
    ))
    .with_child(crate::report::label(caption, 15.0, INK));
}

/// # Sync Update Notice
///
/// Takes the update state and existing notice entities. Receives a completed
/// background check without waiting and creates or removes the notice.
/// Returns nothing.
fn sync_update_notice(
    mut commands: Commands,
    mut state: ResMut<UpdateState>,
    roots: Query<Entity, With<UpdateNotice>>,
    cameras: Query<Entity, With<MainCamera>>,
) {
    let received = state.receiver.as_ref().and_then(|r| r.lock().ok().map(|rx| rx.try_recv()));
    match received {
        Some(Ok(update)) => {
            state.update = Some(update);
            state.receiver = None;
        }
        Some(Err(mpsc::TryRecvError::Disconnected)) => state.receiver = None,
        _ => {}
    }
    if state.dismissed {
        for root in &roots {
            commands.entity(root).despawn();
        }
        return;
    }
    if !roots.is_empty() {
        return;
    }
    let (Some(update), Ok(camera)) = (state.update.as_ref(), cameras.single()) else {
        return;
    };
    commands
        .spawn((
            UpdateNotice,
            ModeRoot(AppMode::MainMenu),
            bevy::ui::UiTargetCamera(camera),
            GlobalZIndex(40),
            Node {
                position_type: PositionType::Absolute,
                right: px(24),
                top: px(275),
                width: px(380),
                max_width: percent(94),
                ..crate::panel_node()
            },
            BackgroundColor(hex(CREAM).with_alpha(0.97)),
            BorderColor::all(hex(INK)),
        ))
        .with_children(|p| {
            p.spawn(crate::report::label("Update Available", 22.0, INK));
            p.spawn(crate::report::label(
                format!("SimplerEconomy {} is available. You have {}.", update.version, current_version()),
                15.0,
                INK,
            ));
            p.spawn(Node { column_gap: px(8), ..default() }).with_children(|row| {
                notice_button(row, "View Release", UpdateAction::Open);
                notice_button(row, "Dismiss", UpdateAction::Dismiss);
            });
        });
}

/// # On Update Click
///
/// Takes a pointer click and the update state. Opens the available release's
/// repository page or dismisses the notice. Returns nothing.
fn on_update_click(
    click: On<bevy::picking::events::PointerPress>,
    actions: Query<&UpdateAction>,
    parents: Query<&ChildOf>,
    mut state: ResMut<UpdateState>,
) {
    if click.original_event_target() != click.entity || click.button != bevy::picking::pointer::PointerButton::Primary {
        return;
    }
    let mut entity = click.entity;
    let action = loop {
        if let Ok(action) = actions.get(entity) {
            break *action;
        }
        match parents.get(entity) {
            Ok(parent) => entity = parent.parent(),
            Err(_) => return,
        }
    };
    match action {
        UpdateAction::Open => {
            if let Some(update) = state.update.as_ref() {
                if is_repository_url(&update.url) {
                    let _ = crate::report::open_link(&update.url);
                }
            }
        }
        UpdateAction::Dismiss => state.dismissed = true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// # Version
    ///
    /// Takes a version string and returns its parsed value, failing the test
    /// when parsing fails.
    fn version(text: &str) -> Version {
        parse_version(text).unwrap()
    }

    /// # Release JSON
    ///
    /// Takes a tag, title, and release flags and returns one release as JSON.
    fn release(tag: &str, title: Option<&str>, draft: bool, prerelease: bool) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "name": title,
            "draft": draft,
            "prerelease": prerelease,
            "html_url": format!("{}releases/tag/{}", REPOSITORY_URL, tag),
        })
    }

    /// # Parse Release Names
    ///
    /// Checks version extraction from the repository's inconsistent names.
    #[test]
    fn parses_inconsistent_release_names() {
        for (text, expected) in [
            ("V0.8.2", "0.8.2"),
            ("Pre-Alpha0.8.1", "0.8.1"),
            ("v0.8.0 Pre-Alpha and Editor", "0.8.0"),
            ("V 0.1.0 Pre-AMV-rework", "0.1.0"),
            ("v1.2.3-beta.2+build.4", "1.2.3-beta.2"),
            ("0.8.7 (Bevy client 0.1.0)", "0.8.7"),
        ] {
            assert_eq!(version(text).to_string(), expected, "{text}");
        }
        for text in ["", "Alpha", "Pre-Alpha-and-Editor", "v1.2", "1.2.3.4", "999999999999999999999.0.0"] {
            assert_eq!(parse_version(text), None, "{text}");
        }
    }

    /// # Select Highest Release
    ///
    /// Checks tag precedence, title fallback, numeric ordering, drafts, and
    /// prereleases.
    #[test]
    fn selects_highest_published_release() {
        let mut releases = vec![
            release("Pre-Alpha-and-Editor", Some("v0.8.0 Pre-Alpha and Editor"), false, true),
            release("Alpha", Some("V 0.1.0 Pre-AMV-rework"), false, false),
            release("V0.8.2", Some("V9.0.0"), false, false),
            release("Pre-Alpha0.8.1", None, false, false),
            release("V2.0.0", None, true, false),
        ];
        let json = serde_json::Value::Array(releases.clone()).to_string();
        assert_eq!(select_update(&json, "0.8.0").unwrap().version, version("0.8.2"));

        releases.push(release("next", Some("V 0.8.10 Pre-Alpha"), false, true));
        releases.push(release("V0.8.9", None, false, false));
        let json = serde_json::Value::Array(releases).to_string();
        let update = select_update(&json, "0.8.7").unwrap();
        assert_eq!(update.version, version("0.8.10"));
        assert_eq!(update.url, format!("{}releases/tag/next", REPOSITORY_URL));

        for tag_or_title in [
            release("Pre-Alpha0.9.0", None, false, true),
            release("Alpha", Some("V 0.1.0 Pre-AMV-rework"), false, false),
            release("Pre-Alpha-and-Editor", Some("v0.8.0 Pre-Alpha and Editor"), false, true),
        ] {
            let json = serde_json::json!([tag_or_title]).to_string();
            assert!(select_update(&json, "0.0.1").is_some());
        }
    }

    /// # No Newer Release
    ///
    /// Checks equal and older versions, empty lists, malformed responses, and
    /// prerelease ordering.
    #[test]
    fn ignores_current_older_and_invalid_releases() {
        let json = serde_json::json!([release("V0.8.7", None, false, false)]).to_string();
        assert!(select_update(&json, "0.8.7").is_none());
        assert!(select_update(&json, "0.9.0").is_none());
        assert!(select_update("[]", "0.8.7").is_none());
        assert!(select_update(r#"{"message":"API rate limit exceeded"}"#, "0.8.7").is_none());
        assert!(select_update("not json", "0.8.7").is_none());
        assert!(version("0.9.0-beta.2") < version("0.9.0-beta.10"));
        assert!(version("0.9.0-beta.10") < version("0.9.0"));
    }

    /// # Restrict Release Links
    ///
    /// Checks allowed repository links and rejects links to other locations.
    #[test]
    fn allows_only_repository_release_links() {
        assert!(is_repository_url("https://github.com/JeremyDaug/SimplerEconomy/releases/tag/V0.8.2"));
        for url in [
            "http://github.com/JeremyDaug/SimplerEconomy/releases",
            "https://github.com/JeremyDaug/SimplerEconomy.evil/releases",
            "https://github.com.evil.example/JeremyDaug/SimplerEconomy/releases",
            "https://github.com/JeremyDaug/Other/releases",
            "https://github.com/JeremyDaug/SimplerEconomy/../Other",
            "https://github.com/JeremyDaug/SimplerEconomy/%2e%2e/Other",
            "https://github.com/JeremyDaug/SimplerEconomy/\\evil",
            "file:///tmp/release",
        ] {
            assert!(!is_repository_url(url), "{url}");
        }
    }
}
