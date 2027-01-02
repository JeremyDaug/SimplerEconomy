//! # Bug Reports and Suggestions
//!
//! Editorial form that prepares a GitHub issue or an email for the player to
//! review and send. No report is transmitted automatically.

use std::sync::OnceLock;

use bevy::ecs::message::MessageMutator;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input::{ButtonState, keyboard::KeyboardInput};
use bevy::picking::Pickable;
use bevy::picking::events::PointerPress;
use bevy::prelude::*;
use bevy::ui_widgets::Button;
use bevy::window::PrimaryWindow;

use crate::palette::{hex, CREAM, INK, PAPER_SHADE};
use crate::{AppMode, MainCamera, View};

/// Destination for emailed reports. Email is hidden while this is empty.
pub const REPORT_EMAIL: &str = "";

const GITHUB_NEW_ISSUE: &str = "https://github.com/JeremyDaug/SimplerEconomy/issues/new";
const GITHUB_URL_LIMIT: usize = 6000;
const EMAIL_URL_LIMIT: usize = 2000;
const RED: u32 = 0xB3261E;
const MUTED: u32 = 0x5E5952;
const ACTIVE: u32 = 0xF1DFA8;
const FIELD_BG: u32 = 0xFFFCF3;

/// Kind of message the player is writing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ReportKind {
    #[default]
    Bug,
    Suggestion,
}

impl ReportKind {
    /// # Label
    ///
    /// Takes the report kind and returns its repository label.
    fn label(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Suggestion => "enhancement",
        }
    }

    /// # Title Prefix
    ///
    /// Takes the report kind and returns the prefix placed before the title.
    fn title_prefix(self) -> &'static str {
        match self {
            Self::Bug => "Bug",
            Self::Suggestion => "Enhancement",
        }
    }
}

/// Editable text fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Field {
    #[default]
    Title,
    Description,
}

/// Text and a character-based editing cursor.
#[derive(Clone, Debug, Default)]
struct Editor {
    text: String,
    cursor: usize,
    all_selected: bool,
}

impl Editor {
    /// # Byte Index
    ///
    /// Takes a character index in this editor and returns the corresponding
    /// UTF-8 byte index, or the end of the text.
    fn byte_index(&self, index: usize) -> usize {
        self.text.char_indices().nth(index).map_or(self.text.len(), |(i, _)| i)
    }

    /// # Delete Selection
    ///
    /// Clears this editor when all of its text is selected and returns
    /// whether anything was selected.
    fn delete_selection(&mut self) -> bool {
        if !self.all_selected {
            return false;
        }
        self.text.clear();
        self.cursor = 0;
        self.all_selected = false;
        true
    }

    /// # Insert
    ///
    /// Inserts text at the cursor, replacing a selection. Keeps newlines only
    /// when multiline is true, ignores other control characters, and stops at
    /// the given character limit. Returns nothing.
    fn insert(&mut self, input: &str, multiline: bool, limit: usize) {
        let normalized = input.replace("\r\n", "\n");
        let mut chars = normalized.chars().peekable();
        if chars.peek().is_some() {
            self.delete_selection();
        }
        let mut len = self.text.chars().count();
        while let Some(raw) = chars.next() {
            let ch = match raw {
                '\r' => '\n',
                '\t' => ' ',
                c => c,
            };
            if len >= limit {
                break;
            }
            if ch.is_control() && !(multiline && ch == '\n') {
                continue;
            }
            let at = self.byte_index(self.cursor);
            self.text.insert(at, ch);
            self.cursor += 1;
            len += 1;
        }
    }

    /// # Erase
    ///
    /// Removes the selection or the character before the cursor. With forward
    /// true, removes the character after the cursor instead. Returns nothing.
    fn erase(&mut self, forward: bool) {
        if self.delete_selection() {
            return;
        }
        let len = self.text.chars().count();
        if forward {
            if self.cursor < len {
                let at = self.byte_index(self.cursor);
                self.text.remove(at);
            }
        } else if self.cursor > 0 {
            self.cursor -= 1;
            let at = self.byte_index(self.cursor);
            self.text.remove(at);
        }
    }
}

/// Non-personal game information attached to a report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ReportContext {
    version: String,
    os: String,
    day: u64,
    screen: String,
}

impl ReportContext {
    /// # Footer
    ///
    /// Formats this context as the end of a report body and returns it.
    fn footer(&self) -> String {
        format!(
            "\n\n---\nGame version: {}\nOS: {}\nDay: {}\nScreen: {}",
            self.version, self.os, self.day, self.screen
        )
    }
}

/// The report form and its editing state.
#[derive(Resource, Default)]
pub struct ReportState {
    open: bool,
    kind: ReportKind,
    focus: Field,
    title: Editor,
    description: Editor,
    context: ReportContext,
    status: String,
    ctrl: [bool; 2],
    command: [bool; 2],
    alt: [bool; 2],
    follow_cursor: bool,
}

impl ReportState {
    /// # Editor
    ///
    /// Returns the mutable editor for the focused field of this form.
    fn editor(&mut self) -> &mut Editor {
        match self.focus {
            Field::Title => &mut self.title,
            Field::Description => &mut self.description,
        }
    }

    /// # Focus
    ///
    /// Moves this form's focus to the given field and places its cursor at
    /// the end. Returns nothing.
    fn focus_field(&mut self, field: Field) {
        self.focus = field;
        let editor = self.editor();
        editor.cursor = editor.text.chars().count();
        editor.all_selected = false;
        self.follow_cursor = true;
    }

    /// # Subject
    ///
    /// Returns the encoded subject shared by both sending options, shortening
    /// very long titles so the subject cannot exceed the link limits.
    fn encoded_subject(&self) -> String {
        let title: String = self.title.text.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let subject = format!("[{}] {}", self.kind.title_prefix(), title);
        let mut out = String::new();
        for ch in subject.chars() {
            let encoded = encode_char(ch);
            if out.len() + encoded.len() > 600 {
                out.push_str("...");
                break;
            }
            out.push_str(&encoded);
        }
        out
    }
}

/// Destination of a prepared report.
#[derive(Clone, Copy)]
enum Channel {
    Github,
    Email,
}

/// # Encode Character
///
/// Takes one character and returns its UTF-8 percent encoding. RFC 3986
/// unreserved characters remain unchanged.
fn encode_char(ch: char) -> String {
    let mut buf = [0u8; 4];
    let mut out = String::new();
    for &b in ch.encode_utf8(&mut buf).as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
    out
}

/// # Encode
///
/// Takes text and returns it percent-encoded for use in a URL component.
fn encode(text: &str) -> String {
    text.chars().map(encode_char).collect()
}

/// # Encode Body
///
/// Takes body text and a channel and returns its encoding. Email line breaks
/// are encoded as CRLF, as required by mailto links.
fn encode_body(text: &str, channel: Channel) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        out.push_str(&encode_body_char(ch, channel));
    }
    out
}

/// # Encode Body Character
///
/// Takes one character and a channel and returns the encoded character,
/// converting newlines for email.
fn encode_body_char(ch: char, channel: Channel) -> String {
    if ch == '\n' && matches!(channel, Channel::Email) {
        "%0D%0A".into()
    } else {
        encode_char(ch)
    }
}

/// # Build Link
///
/// Takes a URL prefix, a form, a channel, and a maximum length. Appends the
/// encoded description and context, shortening the description at a character
/// boundary when needed while retaining the context. Returns the URL.
fn build_link(prefix: String, state: &ReportState, channel: Channel, limit: usize) -> String {
    let intro = format!("Type: {}\n\n", match state.kind {
        ReportKind::Bug => "Bug report",
        ReportKind::Suggestion => "Enhancement suggestion",
    });
    let mut url = prefix;
    url.push_str(&encode_body(&intro, channel));
    let description = encode_body(&state.description.text.trim(), channel);
    let footer = encode_body(&state.context.footer(), channel);
    if url.len() + description.len() + footer.len() <= limit {
        url.push_str(&description);
        url.push_str(&footer);
        return url;
    }
    let marker = encode_body("\n\n[Description truncated]", channel);
    let budget = limit.saturating_sub(url.len() + marker.len() + footer.len());
    let mut used = 0;
    for ch in state.description.text.trim().chars() {
        let encoded = encode_body_char(ch, channel);
        if used + encoded.len() > budget {
            break;
        }
        used += encoded.len();
        url.push_str(&encoded);
    }
    url.push_str(&marker);
    url.push_str(&footer);
    url
}

/// # GitHub URL
///
/// Takes the report form and returns a prefilled GitHub new-issue URL with
/// the matching bug or enhancement label.
fn github_url(state: &ReportState) -> String {
    let prefix = format!(
        "{}?title={}&labels={}&body=",
        GITHUB_NEW_ISSUE,
        state.encoded_subject(),
        encode(state.kind.label())
    );
    build_link(prefix, state, Channel::Github, GITHUB_URL_LIMIT)
}

/// # Email URL
///
/// Takes the report form and a destination address. Returns a prefilled
/// mailto URL, or None when the destination is empty.
fn email_url(state: &ReportState, address: &str) -> Option<String> {
    let address = address.trim();
    if address.is_empty() {
        return None;
    }
    let recipient = match address.split_once('@') {
        Some((local, domain)) => format!("{}@{}", encode(local), encode(domain)),
        None => encode(address),
    };
    let prefix = format!("mailto:{}?subject={}&body=", recipient, state.encoded_subject());
    Some(build_link(prefix, state, Channel::Email, EMAIL_URL_LIMIT))
}

/// # Game Version
///
/// Reads the version recorded in the root package manifest at compile time
/// and returns the game and Bevy client versions.
pub(crate) fn game_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let manifest = include_str!("../../../Cargo.toml");
        let mut in_package = false;
        let mut game = env!("CARGO_PKG_VERSION");
        for line in manifest.lines().map(str::trim) {
            if line.starts_with('[') {
                in_package = line == "[package]";
            } else if in_package {
                if let Some((key, value)) = line.split_once('=') {
                    if key.trim() == "version" {
                        game = value.trim().trim_matches('"');
                        break;
                    }
                }
            }
        }
        format!("{} (Bevy client {})", game, env!("CARGO_PKG_VERSION"))
    })
}

/// # Open Link
///
/// Takes a prepared HTTP or mailto URL and asks the operating system's
/// default handler to open it, without using a shell. Returns an error
/// message if the URL is unsupported or cannot be opened.
pub(crate) fn open_link(url: &str) -> Result<(), String> {
    if !url.starts_with(GITHUB_NEW_ISSUE) && !url.starts_with("mailto:") && !crate::update_check::is_repository_url(url) {
        return Err("Unsupported report link.".into());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                operation: *const u16,
                file: *const u16,
                parameters: *const u16,
                directory: *const u16,
                show: i32,
            ) -> isize;
        }
        let operation: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let file: Vec<u16> = std::ffi::OsStr::new(url).encode_wide().chain(std::iter::once(0)).collect();
        // Both strings are null-terminated and remain alive for the call.
        let result = unsafe {
            ShellExecuteW(std::ptr::null_mut(), operation.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1)
        };
        if result > 32 {
            Ok(())
        } else {
            Err(format!("Windows could not open the link (code {}).", result))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::process::{Command, Stdio};
        #[cfg(target_os = "macos")]
        let program = "open";
        #[cfg(not(target_os = "macos"))]
        let program = "xdg-open";
        let mut child = Command::new(program)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not open the link: {}", e))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// Click actions of the report form.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
enum ReportAction {
    Open,
    Close,
    Select(ReportKind),
    Focus(Field),
    Github,
    Email,
}

/// Root overlay of the report form.
#[derive(Component)]
struct ReportRoot;

/// Dynamic text in the report form.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum ReportText {
    Title,
    Description,
    Context,
    Status,
}

/// Screen resources used to describe where the player is.
#[derive(bevy::ecs::system::SystemParam)]
struct Screens<'w> {
    mode: Res<'w, State<AppMode>>,
    view: Res<'w, View>,
    snapshot: Res<'w, crate::sim_bridge::SimSnapshot>,
    expanded: Res<'w, crate::good_details::ExpandedDetails>,
    tech: Res<'w, crate::tech_tree::TechTreeState>,
    actors: Res<'w, crate::actor_summary::ActorSummaryState>,
    foreign: Res<'w, crate::foreign_exchange::ForeignExchangeState>,
    firm: ResMut<'w, crate::player_firm::PlayerFirmState>,
    help: ResMut<'w, crate::HelpOpen>,
}

impl Screens<'_> {
    /// # Screen Name
    ///
    /// Returns a generic name for the foremost screen, without actor or
    /// player names.
    fn name(&self) -> &'static str {
        use crate::player_firm::FirmTab;
        if self.firm.open && !self.firm.detached {
            match self.firm.tab {
                FirmTab::Home => "Player Firm - Home",
                FirmTab::ModuleEditor(_) => "Player Firm - Module Editor",
                FirmTab::Goods => "Player Firm - Goods & Pricing",
                FirmTab::Budget => "Player Firm - Budget & Shares",
            }
        } else if self.actors.open {
            "Actors"
        } else if self.tech.open {
            "Tech Tree"
        } else if self.expanded.is_open() {
            "Good Details"
        } else if self.foreign.open {
            "Foreign Exchange"
        } else if self.help.0 {
            "Controls & Shortcuts"
        } else {
            match *self.view {
                View::HomeHex => "Region Hex",
                View::MarketLens => "Market Lens",
            }
        }
    }
}

/// Registers the report form.
pub(crate) struct ReportPlugin;

impl Plugin for ReportPlugin {
    /// # Build
    ///
    /// Takes the application and registers the report resource, click
    /// observer, input capture, and form rendering. Returns nothing.
    fn build(&self, app: &mut App) {
        app.init_resource::<ReportState>()
            .add_observer(on_report_click)
            .add_systems(PreUpdate, capture_report_input.after(bevy::input::InputSystems))
            .add_systems(Update, sync_report.after(crate::handle_keys))
            .add_systems(PostUpdate, follow_report_cursor.before(bevy::ui::UiSystems::Layout));
    }
}

/// # Label
///
/// Takes text, font size, and a color and returns a non-picking, wrapping
/// text bundle.
pub(crate) fn label(value: impl Into<String>, size: f32, color: u32) -> impl Bundle {
    (
        Text::new(value),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(hex(color)),
        TextLayout::new(Justify::Left, LineBreak::WordOrCharacter),
        Pickable::IGNORE,
    )
}

/// # Spawn Report Button
///
/// Takes the top bar and adds the red Report button to it. Returns nothing.
pub(crate) fn spawn_report_button(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Button,
        ReportAction::Open,
        Node {
            width: px(82),
            height: px(38),
            flex_shrink: 0.0,
            border: UiRect::all(px(2)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(6)),
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(RED)),
    ))
    .with_child((
        Text::new("Report"),
        TextLayout::no_wrap(),
        TextFont { font_size: FontSize::Px(17.0), ..default() },
        TextColor(hex(0xFFFFFF)),
        Pickable::IGNORE,
    ));
}

/// # Button
///
/// Takes a parent, caption, action, and minimum width, and adds an Editorial
/// button to the parent. Returns nothing.
fn button(p: &mut ChildSpawnerCommands, caption: &str, action: ReportAction, width: f32) {
    p.spawn((
        Button,
        action,
        Node {
            min_width: px(width),
            height: px(34),
            flex_shrink: 0.0,
            border: UiRect::all(px(1)),
            padding: UiRect::horizontal(px(10)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(CREAM)),
    ))
    .with_child(label(caption, 15.0, INK));
}

/// # Field Box
///
/// Takes a parent, field, and height, and adds a clickable text entry box.
/// Returns nothing.
fn field_box(p: &mut ChildSpawnerCommands, field: Field, height: f32) {
    let title = field == Field::Title;
    p.spawn(label(if title { "Title" } else { "Description" }, 15.0, INK));
    p.spawn((
        Button,
        ReportAction::Focus(field),
        ScrollPosition::default(),
        Node {
            width: percent(100),
            height: px(height),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            padding: UiRect::axes(px(10), px(7)),
            border: UiRect::all(px(if title { 2 } else { 1 })),
            overflow: if title { Overflow::clip() } else { Overflow::scroll_y() },
            ..default()
        },
        BorderColor::all(hex(INK)),
        BackgroundColor(hex(FIELD_BG)),
    ))
    .with_child((
        label("", 15.0, INK),
        if title { ReportText::Title } else { ReportText::Description },
        Node { width: percent(100), flex_shrink: 0.0, ..default() },
    ));
}

/// # On Report Click
///
/// Takes a pointer click and the report and screen state. Opens or closes the
/// form, selects its kind or field, or opens the chosen sending application.
/// Returns nothing.
fn on_report_click(
    click: On<PointerPress>,
    actions: Query<&ReportAction>,
    parents: Query<&ChildOf>,
    mut state: ResMut<ReportState>,
    mut screens: Screens,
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
        ReportAction::Open => {
            if *screens.mode.get() != AppMode::Playing {
                return;
            }
            state.context = ReportContext {
                version: game_version().into(),
                os: std::env::consts::OS.into(),
                day: screens.snapshot.day,
                screen: screens.name().into(),
            };
            state.open = true;
            state.ctrl = [false; 2];
            state.command = [false; 2];
            state.alt = [false; 2];
            state.status.clear();
            let focus = state.focus;
            state.focus_field(focus);
            screens.firm.proc_search_focus = false;
            screens.help.close();
        }
        ReportAction::Close => state.open = false,
        ReportAction::Select(kind) => state.kind = kind,
        ReportAction::Focus(field) => state.focus_field(field),
        ReportAction::Github | ReportAction::Email => {
            if state.title.text.trim().is_empty() || state.description.text.trim().is_empty() {
                state.status = "Please enter both a title and a description.".into();
                return;
            }
            let url = if action == ReportAction::Github {
                Some(github_url(&state))
            } else {
                email_url(&state, REPORT_EMAIL)
            };
            if let Some(url) = url {
                state.status = match open_link(&url) {
                    Ok(()) if url.contains(&encode("[Description truncated]")) =>
                        "Opened with a shortened description. Review it before sending.".into(),
                    Ok(()) => "Opened. Review your message and send it from there.".into(),
                    Err(e) => e,
                };
            }
        }
    }
}

/// Entry boxes that can scroll.
type FieldBoxes<'w, 's> = Query<
    'w,
    's,
    (&'static ReportAction, &'static mut ScrollPosition, &'static ComputedNode),
    Without<ReportRoot>,
>;

/// # Capture Report Input
///
/// Takes keyboard, wheel, and window input. While the form is open, edits the
/// focused field or closes the form, scrolls its description, and prevents
/// keyboard and main-window scrolling input from reaching the game.
/// Returns nothing.
#[allow(clippy::too_many_arguments)]
fn capture_report_input(
    mut state: ResMut<ReportState>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut typed: ResMut<Messages<KeyboardInput>>,
    mut wheel: MessageMutator<MouseWheel>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut boxes: FieldBoxes,
    mut clipboard: Option<ResMut<bevy::clipboard::Clipboard>>,
) {
    let primary = primary.iter().next();
    let events: Vec<KeyboardInput> = if state.open {
        typed.drain().collect()
    } else {
        Vec::new()
    };

    if !state.open {
        // Wheel events still have to be consumed by this reader.
        for _ in wheel.read() {}
        return;
    }

    // Modifier state may include a key held down before the form opened.
    let mut ctrl = state.ctrl;
    let mut command = state.command;
    let mut alt = state.alt;
    ctrl[0] |= keys.pressed(KeyCode::ControlLeft);
    ctrl[1] |= keys.pressed(KeyCode::ControlRight);
    command[0] |= keys.pressed(KeyCode::SuperLeft);
    command[1] |= keys.pressed(KeyCode::SuperRight);
    alt[0] |= keys.pressed(KeyCode::AltLeft);
    alt[1] |= keys.pressed(KeyCode::AltRight);

    let mut close = keys.just_pressed(KeyCode::Escape);
    for ev in events {
        let pressed = ev.state == ButtonState::Pressed;
        match ev.key_code {
            KeyCode::ControlLeft => ctrl[0] = pressed,
            KeyCode::ControlRight => ctrl[1] = pressed,
            KeyCode::SuperLeft => command[0] = pressed,
            KeyCode::SuperRight => command[1] = pressed,
            KeyCode::AltLeft => alt[0] = pressed,
            KeyCode::AltRight => alt[1] = pressed,
            _ => {}
        }
        if !pressed || Some(ev.window) != primary {
            continue;
        }
        if ev.key_code == KeyCode::Escape {
            close = true;
            break;
        }
        let shortcut = ctrl.iter().any(|v| *v) || command.iter().any(|v| *v);
        let alt_gr = shortcut && alt.iter().any(|v| *v);
        let field = state.focus;
        let multiline = field == Field::Description;
        let limit = if multiline { 10000 } else { 150 };

        if shortcut && !alt_gr {
            match ev.key_code {
                KeyCode::KeyA => state.editor().all_selected = true,
                KeyCode::KeyV => {
                    if let Some(clipboard) = clipboard.as_deref_mut() {
                        if let bevy::clipboard::ClipboardRead::Ready(Ok(text)) = clipboard.fetch_text() {
                            state.editor().insert(&text, multiline, limit);
                        }
                    }
                }
                _ => {}
            }
            state.follow_cursor = true;
            continue;
        }

        match ev.key_code {
            KeyCode::Tab => {
                state.focus_field(if multiline { Field::Title } else { Field::Description });
                state.status.clear();
            }
            KeyCode::Enter | KeyCode::NumpadEnter => {
                if multiline {
                    state.editor().insert("\n", true, limit);
                } else {
                    state.focus_field(Field::Description);
                }
            }
            KeyCode::Backspace => state.editor().erase(false),
            KeyCode::Delete => state.editor().erase(true),
            KeyCode::ArrowLeft => {
                let e = state.editor();
                e.cursor = e.cursor.saturating_sub(1);
                e.all_selected = false;
            }
            KeyCode::ArrowRight => {
                let e = state.editor();
                e.cursor = (e.cursor + 1).min(e.text.chars().count());
                e.all_selected = false;
            }
            KeyCode::Home => {
                let e = state.editor();
                let chars: Vec<char> = e.text.chars().collect();
                while e.cursor > 0 && chars[e.cursor - 1] != '\n' {
                    e.cursor -= 1;
                }
                e.all_selected = false;
            }
            KeyCode::End => {
                let e = state.editor();
                let chars: Vec<char> = e.text.chars().collect();
                while e.cursor < chars.len() && chars[e.cursor] != '\n' {
                    e.cursor += 1;
                }
                e.all_selected = false;
            }
            _ => {
                if let Some(text) = ev.text {
                    state.editor().insert(&text, multiline, limit);
                }
            }
        }
        state.follow_cursor = true;
    }
    state.ctrl = ctrl;
    state.command = command;
    state.alt = alt;

    for ev in wheel.read() {
        if Some(ev.window) == primary {
            state.follow_cursor = false;
            let delta = match ev.unit {
                MouseScrollUnit::Line => ev.y * 28.0,
                MouseScrollUnit::Pixel => ev.y,
            };
            for (action, mut scroll, computed) in &mut boxes {
                if *action == ReportAction::Focus(Field::Description) {
                    let max = ((computed.content_size().y - computed.size().y) * computed.inverse_scale_factor()).max(0.0);
                    scroll.y = (scroll.y - delta).clamp(0.0, max);
                }
            }
            ev.x = 0.0;
            ev.y = 0.0;
        }
    }

    keys.reset_all();
    mouse.reset_all();
    if close {
        state.open = false;
        state.ctrl = [false; 2];
        state.command = [false; 2];
        state.alt = [false; 2];
    }
}

/// # Display Editor
///
/// Takes an editor, whether it has focus, and whether it is the title.
/// Returns display text with a caret, showing the portion of a long title
/// around that caret.
fn display_editor(editor: &Editor, focused: bool, title: bool) -> String {
    if editor.text.is_empty() && !focused {
        return if title { "Short summary".into() } else { "Describe what happened or what you would like to see.".into() };
    }
    let mut chars: Vec<char> = editor.text.chars().collect();
    if focused {
        chars.insert(editor.cursor.min(chars.len()), '|');
    }
    if title && chars.len() > 72 {
        let center = if focused { editor.cursor } else { chars.len() };
        let start = center.saturating_sub(60).min(chars.len() - 72);
        chars.drain(..start);
        chars.truncate(72);
    }
    chars.into_iter().collect()
}

/// # Sync Report
///
/// Takes the report form and creates, updates, or removes its UI on the main
/// camera. Updates existing entities in place so pointer clicks remain valid.
/// Returns nothing.
#[allow(clippy::type_complexity)]
fn sync_report(
    mut commands: Commands,
    mut state: ResMut<ReportState>,
    mode: Res<State<AppMode>>,
    cameras: Query<Entity, With<MainCamera>>,
    roots: Query<Entity, With<ReportRoot>>,
    mut texts: Query<(&ReportText, &mut Text, &mut TextColor)>,
    mut controls: Query<(&ReportAction, &mut BackgroundColor, &mut Node, &mut BorderColor)>,
) {
    if state.open && *mode.get() != AppMode::Playing {
        state.open = false;
    }
    if !state.open {
        for root in &roots {
            commands.entity(root).despawn();
        }
        return;
    }
    if roots.is_empty() {
        let Ok(camera) = cameras.single() else { return };
        commands
            .spawn((
                ReportRoot,
                bevy::ui::UiTargetCamera(camera),
                GlobalZIndex(100),
                Pickable::default(),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    right: px(0),
                    top: px(0),
                    bottom: px(0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    padding: UiRect::top(px(crate::framing::TOP_BAR_HEIGHT)),
                    ..default()
                },
            ))
            .with_children(|root| {
                root.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        right: px(0),
                        top: px(crate::framing::TOP_BAR_HEIGHT),
                        bottom: px(0),
                        ..default()
                    },
                    BackgroundColor(hex(INK).with_alpha(0.35)),
                    Pickable::IGNORE,
                ));
                root.spawn((
                    Node {
                        width: px(720),
                        max_width: percent(96),
                        max_height: percent(96),
                        overflow: Overflow::scroll_y(),
                        ..crate::panel_node()
                    },
                    ScrollPosition::default(),
                    BackgroundColor(hex(CREAM)),
                    BorderColor::all(hex(INK)),
                ))
                .with_children(|p| {
                    p.spawn(Node {
                        width: percent(100),
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn(label("Bug Report or Suggestion", 24.0, INK));
                        button(row, "Close", ReportAction::Close, 76.0);
                    });
                    p.spawn(Node { column_gap: px(8), ..default() }).with_children(|row| {
                        button(row, "Bug Report", ReportAction::Select(ReportKind::Bug), 130.0);
                        button(row, "Suggestion", ReportAction::Select(ReportKind::Suggestion), 130.0);
                    });
                    field_box(p, Field::Title, 40.0);
                    field_box(p, Field::Description, 180.0);
                    p.spawn((
                        Node {
                            width: percent(100),
                            padding: UiRect::all(px(8)),
                            ..default()
                        },
                        BackgroundColor(hex(PAPER_SHADE)),
                    ))
                    .with_child((label("", 13.0, MUTED), ReportText::Context, Node { width: percent(100), ..default() }));
                    p.spawn((label(
                        "GitHub issues are public and need a GitHub account. Do not include personal information.",
                        14.0,
                        INK,
                    ), Node { width: percent(100), ..default() }));
                    p.spawn(Node { column_gap: px(8), flex_wrap: FlexWrap::Wrap, row_gap: px(6), ..default() })
                        .with_children(|row| {
                            button(row, "Open GitHub Issue", ReportAction::Github, 170.0);
                            if !REPORT_EMAIL.trim().is_empty() {
                                button(row, "Send Email", ReportAction::Email, 130.0);
                            }
                        });
                    p.spawn((label("", 13.0, MUTED), ReportText::Status));
                });
            });
        return;
    }

    let context = &state.context;
    for (kind, mut text, mut color) in &mut texts {
        let (value, ink) = match kind {
            ReportText::Title => (
                display_editor(&state.title, state.focus == Field::Title, true),
                if state.title.text.is_empty() && state.focus != Field::Title { MUTED } else { INK },
            ),
            ReportText::Description => (
                display_editor(&state.description, state.focus == Field::Description, false),
                if state.description.text.is_empty() && state.focus != Field::Description { MUTED } else { INK },
            ),
            ReportText::Context => (
                format!(
                    "Included automatically: version {} | {} | Day {} | {}",
                    context.version, context.os, context.day, context.screen
                ),
                MUTED,
            ),
            ReportText::Status => (state.status.clone(), MUTED),
        };
        if text.0 != value {
            text.0 = value;
        }
        if color.0 != hex(ink) {
            color.0 = hex(ink);
        }
    }
    for (action, mut bg, mut node, mut border) in &mut controls {
        match *action {
            ReportAction::Select(kind) => {
                let want = hex(if state.kind == kind { ACTIVE } else { CREAM });
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            ReportAction::Github => {
                let want = hex(ACTIVE);
                if bg.0 != want {
                    bg.0 = want;
                }
            }
            ReportAction::Focus(field) => {
                let focused = state.focus == field;
                let width = px(if focused { 2 } else { 1 });
                if node.border.left != width {
                    node.border = UiRect::all(width);
                }
                let want = BorderColor::all(hex(if focused { INK } else { 0xA59C89 }));
                if *border != want {
                    *border = want;
                }
            }
            _ => {}
        }
    }
}

/// # Follow Report Cursor
///
/// Takes the report form and its description box. After typing at the end of
/// the description, scrolls that box to show its latest content. Returns
/// nothing.
fn follow_report_cursor(state: ResMut<ReportState>, mut boxes: FieldBoxes) {
    if !state.open || !state.follow_cursor {
        return;
    }
    if state.focus == Field::Description {
        let e = &state.description;
        for (action, mut scroll, computed) in &mut boxes {
            if *action == ReportAction::Focus(Field::Description) {
                let max = ((computed.content_size().y - computed.size().y) * computed.inverse_scale_factor()).max(0.0);
                if e.cursor >= e.text.chars().count() {
                    scroll.y = max;
                } else if e.cursor == 0 {
                    scroll.y = 0.0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// # Decode
    ///
    /// Takes a percent-encoded test string and returns its decoded UTF-8 text.
    fn decode(value: &str) -> String {
        let bytes = value.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    /// # Parameter
    ///
    /// Takes a URL and a query parameter name and returns the decoded value.
    fn parameter(url: &str, name: &str) -> String {
        let query = url.split_once('?').unwrap().1;
        let pair = query.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == name)).unwrap();
        decode(pair.1)
    }

    /// # Sample
    ///
    /// Returns a report form containing reserved characters and Unicode.
    fn sample() -> ReportState {
        ReportState {
            title: Editor { text: "Market & prices = 100%? #1 + café".into(), ..default() },
            description: Editor { text: "First line\nSecond & third=3 #tag".into(), ..default() },
            context: ReportContext {
                version: "0.8.7".into(),
                os: "linux".into(),
                day: 42,
                screen: "Market Lens".into(),
            },
            ..default()
        }
    }

    /// # GitHub Bug
    ///
    /// Builds a bug link from the sample and checks its encoded parameters.
    #[test]
    fn github_bug_encodes_title_body_and_context() {
        let state = sample();
        let url = github_url(&state);
        assert!(url.starts_with("https://github.com/JeremyDaug/SimplerEconomy/issues/new?"));
        assert_eq!(url.split_once('?').unwrap().1.split('&').count(), 3);
        assert_eq!(parameter(&url, "title"), "[Bug] Market & prices = 100%? #1 + café");
        assert_eq!(parameter(&url, "labels"), "bug");
        assert_eq!(
            parameter(&url, "body"),
            "Type: Bug report\n\nFirst line\nSecond & third=3 #tag\n\n---\nGame version: 0.8.7\nOS: linux\nDay: 42\nScreen: Market Lens"
        );
    }

    /// # GitHub Suggestion
    ///
    /// Builds a suggestion link and checks the enhancement prefix and label.
    #[test]
    fn github_suggestion_uses_enhancement_label() {
        let mut state = sample();
        state.kind = ReportKind::Suggestion;
        let url = github_url(&state);
        assert_eq!(parameter(&url, "labels"), "enhancement");
        assert!(parameter(&url, "title").starts_with("[Enhancement] "));
        assert!(parameter(&url, "body").starts_with("Type: Enhancement suggestion\n\n"));
    }

    /// # Email
    ///
    /// Compares email and GitHub links and checks that an empty address
    /// disables email.
    #[test]
    fn email_matches_github_and_requires_an_address() {
        let mut state = sample();
        for kind in [ReportKind::Bug, ReportKind::Suggestion] {
            state.kind = kind;
            let github = github_url(&state);
            let email = email_url(&state, "reports@example.com").unwrap();
            assert!(email.starts_with("mailto:reports@example.com?"));
            assert_eq!(parameter(&email, "subject"), parameter(&github, "title"));
            assert_eq!(parameter(&email, "body"), parameter(&github, "body").replace('\n', "\r\n"));
        }
        assert!(email_url(&state, "").is_none());
        assert!(email_url(&state, "   ").is_none());
    }

    /// # Truncation
    ///
    /// Builds links from a long Unicode description and checks both length
    /// limits, truncation notices, and retained context.
    #[test]
    fn long_reports_are_truncated_and_keep_context() {
        let mut state = sample();
        state.description.text = "価格 & stock\n".repeat(2000);
        state.title.text = "長".repeat(150);
        let github = github_url(&state);
        let email = email_url(&state, "reports@example.com").unwrap();
        assert!(github.len() <= GITHUB_URL_LIMIT);
        assert!(email.len() <= EMAIL_URL_LIMIT);
        assert!(parameter(&github, "title").ends_with("..."));
        for body in [parameter(&github, "body"), parameter(&email, "body")] {
            assert!(body.contains("[Description truncated]"));
            assert!(body.ends_with("Day: 42\nScreen: Market Lens") || body.ends_with("Day: 42\r\nScreen: Market Lens"));
            assert!(body.contains("Game version: 0.8.7"));
        }
        assert!(!parameter(&github_url(&sample()), "body").contains("[Description truncated]"));
    }
}
