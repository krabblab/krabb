#[cfg(test)]
mod budget;
mod commands;
mod composer;
mod copy;
mod decode;
mod events;
mod generation;
mod guard;
mod highlight;
mod history;
mod menu;
mod messages;
mod output;
mod parked;
mod persistence;
mod pointer;
mod reconnect;
mod rich;
mod screen;
mod selection;
mod session;
mod statusline;
mod tabs;
mod transcript;

use krabb_core::{
    Result,
    types::{Message, Role},
};

#[cfg(not(windows))]
use crossterm::event::{
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};

use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    buffer::Buffer,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph, Widget},
};

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    hash::{Hash, Hasher},
    ops::Range,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, duplex},
    sync::mpsc,
    time::timeout,
};

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use pointer::ACTION_LABELS;
use selection::{Joint, Link, Mark, Rows, Selection};

use commands::*;
use composer::*;
use events::*;
use generation::*;
use guard::*;
use messages::*;
use persistence::*;
use screen::*;
use statusline::*;
use transcript::*;

pub(super) const ACCENT_COLOR: Color = Color::Rgb(255, 111, 44);
const TRANSCRIPT_LIMIT: usize = 512 * 1024;
const INTERACTION_LIMIT: usize = 12 * 1024;
const INPUT_HISTORY_LIMIT: usize = super::data::HISTORY_LIMIT;
/// Pause allowed between chunks of one paste, and the most events read as one paste.
const PASTE_GAP: Duration = Duration::from_millis(5);
const PASTE_EVENTS: usize = 64 * 1024;

const INPUT_CLOSED: &str = concat!(
    "The TUI closed because the terminal stopped sending input.\n",
    "Run `krabb tui` to open it again."
);

const INPUT_MAX_ROWS: usize = 5;
const COMPOSER_GAP_ROWS: u16 = 1;
/// The shortest window that leaves a blank row between the tab bar and the conversation.
const BAR_GAP_HEIGHT: u16 = 12;
const GENERATION_FRAME_INTERVAL: Duration = Duration::from_millis(40);
const TYPEWRITER_INTERVAL: Duration = Duration::from_millis(16);
const SESSION_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const QUEUE_ROWS: usize = 3;
/// Failed attempts, and saves kept, before a reply the daemon refuses is left unsaved.
const SAVE_ATTEMPTS: u32 = 30;
const UNSAVED_LIMIT: usize = 64;
const UNSAVED: &str = "Krabb could not save a reply, so copy it before you close this window.";

const REIDENTIFIED: &str =
    "Another message already had this reply's identity, so Krabb saves it as a new one.";

const UNSAVED_FIRST: &str = "Krabb is still saving an earlier reply, so press Enter to try again.";

/// The status for COUNT messages that other interfaces added while a reply waited to be saved.
fn concurrent(count: usize) -> String {
    let messages = if count == 1 { "1 message".to_owned() } else { format!("{count} messages") };

    format!("{messages} arrived from elsewhere first, so Krabb saved your reply after them.")
}

/// How long after an interrupt a repeated Esc is still taken as part of it.
const ESCAPE_GRACE: Duration = Duration::from_secs(1);
/// Input events handled before the next redraw, so a burst of wheel ticks draws once.
const EVENT_BATCH: usize = 64;
/// How often tabs in the background check their session, slower than the one shown.
const BACKGROUND_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
const TYPEWRITER_BACKLOG: usize = 96;
const TYPEWRITER_BURST: usize = 2;
const TYPEWRITER_CATCHUP_BURST: usize = 12;

/// How far the typewriter looks ahead for the end of a link or table it reveals whole. A longer
/// one is typed out like any other text, so a stray bracket never stalls the reply.
const REVEAL_LOOKAHEAD: usize = 4096;

/// How long a link label may be before a bracket counts as plain text.
const LINK_LABEL_LIMIT: usize = 256;

const STATUSLINE_ITEMS: [(&str, &str); 6] = [
    ("Title", "title"),
    ("Model", "model"),
    ("Context", "context"),
    ("Session", "session"),
    ("Workspace", "workspace"),
    ("Status", "status"),
];

const STATUSLINE_SCROLL_INTERVAL: Duration = Duration::from_millis(300);

#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
struct TuiPreferences {
    #[serde(deserialize_with = "deserialize_statusline")]
    statusline: StatuslineOptions,
    #[serde(default = "default_typewriter")]
    typewriter: bool,
    /// Whether the setup checklist stays hidden. Left out unless set, since an older terminal
    /// rejects preferences it does not know.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    checklist_hidden: bool,
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct StatuslineOptions {
    title: bool,
    model: bool,
    context: bool,
    session: bool,
    workspace: bool,
    status: bool,
}

impl Default for StatuslineOptions {
    fn default() -> Self {
        Self {
            title: true,
            model: true,
            context: true,
            session: true,
            workspace: true,
            status: false,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SavedStatusline {
    Legacy(String),
    Options(StatuslineOptions),
}

fn deserialize_statusline<'de, D>(
    deserializer: D,
) -> std::result::Result<StatuslineOptions, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let statusline = <SavedStatusline as serde::Deserialize>::deserialize(deserializer)?;

    match statusline {
        SavedStatusline::Legacy(value) => Ok(statusline_from_legacy(&value)),
        SavedStatusline::Options(options) => Ok(options),
    }
}

fn statusline_from_legacy(value: &str) -> StatuslineOptions {
    let mut options = StatuslineOptions {
        title: false,
        model: false,
        context: false,
        session: false,
        workspace: false,
        status: false,
    };

    options.title = value.contains("{name}");
    options.model = value.contains("{model}");
    options.context = value.contains("{context}");
    options.session = value.contains("{session}");
    options.workspace = value.contains("{workspace}");
    options.status = value.contains("{status}");

    if STATUSLINE_ITEMS.iter().all(|(_, item)| !statusline_item_enabled(options, item)) {
        StatuslineOptions::default()
    } else {
        options
    }
}

fn statusline_item_enabled(options: StatuslineOptions, item: &str) -> bool {
    match item {
        "title" => options.title,
        "model" => options.model,
        "context" => options.context,
        "session" => options.session,
        "workspace" => options.workspace,
        "status" => options.status,
        _ => false,
    }
}

fn toggle_statusline_item(options: &mut StatuslineOptions, item: &str) {
    match item {
        "title" => options.title = !options.title,
        "model" => options.model = !options.model,
        "context" => options.context = !options.context,
        "session" => options.session = !options.session,
        "workspace" => options.workspace = !options.workspace,
        "status" => options.status = !options.status,

        _ => {}
    }
}

fn default_typewriter() -> bool {
    true
}

impl Default for TuiPreferences {
    fn default() -> Self {
        Self { statusline: StatuslineOptions::default(), typewriter: true, checklist_hidden: false }
    }
}

/// Where streamed text began, so text that turns out to precede a tool call can be removed.
/// Text streamed before a tool call, kept as transcript ranges that ignore front trimming.
struct Draft {
    ranges: Vec<std::ops::Range<usize>>,
    output: Option<(u64, usize)>,
    reply_pending: bool,
    reply_system: bool,
    /// Whether the last range starts with a label of its own, so an entry can go above it.
    labelled: bool,
}

impl Draft {
    /// Moves the ranges from FROM onward after BYTES were added there, or removed.
    fn shift(&mut self, from: usize, bytes: usize, added: bool) {
        for range in self.ranges.iter_mut().filter(|range| range.start >= from) {
            if added {
                range.start += bytes;
                range.end += bytes;
            } else {
                // A range can start inside a separator that went with the bytes removed.
                range.start = range.start.saturating_sub(bytes);
                range.end = range.end.saturating_sub(bytes);
            }
        }
    }
}

/// The host's line about work still running, as the transcript bytes it occupies. Only one
/// shows at a time, and none outlives its turn, since the saved session never holds it.
struct HostLine {
    range: std::ops::Range<usize>,
    block: String,
}

/// An approval that the daemon issued.
struct Issued {
    /// What runs, in one line.
    summary: String,
    /// How long the daemon keeps it open.
    life: Duration,
}

#[cfg(test)]
impl From<&str> for Issued {
    fn from(summary: &str) -> Self {
        Self { summary: summary.into(), life: super::APPROVAL_LIFE }
    }
}

#[derive(Default)]
struct App {
    transcript: String,
    transcript_trimmed: usize,
    draft: Option<Draft>,
    host_line: Option<HostLine>,
    /// The messages of the last snapshot drawn, by ID, so an event about one of them does not
    /// draw it again.
    drawn: HashSet<String>,
    /// The last message of the last snapshot drawn, which saves name as `after`, so the daemon
    /// can tell how many messages other interfaces added since this window last saw them.
    seen: Option<String>,
    transcript_generation: u64,
    transcript_layout: Option<TranscriptLayout>,
    /// The last layout after the transcript changed, kept apart from the live one so nothing
    /// maps the pointer through stale rows, while the next layout reuses its unchanged blocks.
    reusable_layout: Option<TranscriptLayout>,
    reveal_queue: VecDeque<String>,
    reveal_bytes: usize,
    /// The typewriter waits for the rest of a link or table, so it stops ticking until more
    /// text arrives or the turn ends.
    reveal_waiting: bool,
    input: Vec<char>,
    cursor: usize,
    attachments: Vec<crate::attachments::Attachment>,
    /// The highest attachment number each session gave out, so a number never repeats in a
    /// session once the transcript that showed it is trimmed, and each session counts its own.
    last_labels: HashMap<String, usize>,
    history: Vec<String>,
    history_path: Option<PathBuf>,
    history_index: Option<usize>,
    history_draft: String,
    transcript_scroll: ScrollState,
    mouse_position: Option<(u16, u16)>,
    /// Where the last frame drew the transcript, so mouse movement can skip unneeded redraws.
    transcript_area: Option<Rect>,
    input_scroll: ScrollState,
    input_cursor_needs_visibility: bool,
    input_area: Option<Rect>,
    command_selection: usize,
    approval_selection: usize,
    command_options: Vec<(&'static str, &'static str)>,
    status: String,
    session: String,
    model: String,
    completed_system_messages: Vec<SavedSystemMessage>,
    pending_snapshot_messages: Vec<(String, String)>,
    /// The session's queued messages, in the order their turns start.
    queue: Vec<crate::queue::Queued>,
    /// The session and revision of the last snapshot applied, so polling skips unchanged ones.
    session_revision: Option<(String, String)>,
    model_available: bool,
    context_usage: Option<krabb_core::types::ContextUsage>,
    workspace: String,
    default_workspace: String,
    name: String,
    statusline: StatuslineOptions,
    statusline_draft: StatuslineOptions,
    statusline_picker: bool,
    statusline_selection: usize,
    statusline_started: Option<Instant>,
    statusline_changed: bool,
    /// The open settings menu, what it asked the daemon for, and the latest request's ticket.
    menu: Option<menu::Menu>,
    menu_request: Option<menu::Request>,
    menu_ticket: u64,
    /// Whether the menu's text fit the last time it was drawn.
    menu_fits: bool,
    /// What is left to set up, shown in an empty conversation unless the person hid it.
    checklist: Vec<crate::settings::Step>,
    checklist_hidden: bool,
    /// The message a search opened, and its place once its conversation is loaded.
    target: Option<menu::Target>,
    target_at: Option<Found>,
    /// Why a found message, or the match in it, is not on screen, until the person does
    /// something else.
    missed: String,
    /// The notice that no provider is installed, shown while the conversation is empty.
    startup_notice: String,
    /// The provider this terminal started with when it was not installed.
    missing_provider: Option<String>,
    /// The model `/settings` chose, which tabs opened from now on start with.
    chosen_model: Option<String>,
    preferences_path: PathBuf,
    typewriter: bool,
    theme_enabled: bool,
    generation_active: bool,
    compaction_active: bool,
    session_working: bool,
    running_command: Option<(String, Instant)>,
    generation_started: Option<Instant>,
    compaction_started: Option<Instant>,
    generation_message: &'static str,
    compaction_message: &'static str,
    exiting: bool,
    interrupt_requested: bool,
    reply_pending: bool,
    reply_system: bool,
    approval_reply_pending: bool,
    pending_model: Option<String>,
    pending_workspace: Option<Option<String>>,
    pending_clear: bool,
    context_output: String,
    pending_interactions: VecDeque<PendingInteraction>,
    completed_interactions: Vec<SavedInteraction>,
    interaction_sequence: u64,
    reconnect: reconnect::Reconnect,
    dismissed_approvals: HashSet<String>,
    /// Approvals the daemon issued, by ID, with what each runs. Only these can be answered by
    /// a click, and the picker shows these summaries, never text read back from the transcript.
    issued: HashMap<String, Issued>,
    /// When each approval prompt first appeared, so expired ones stop showing.
    approvals_seen: HashMap<String, Instant>,
    /// Saves the daemon refused, with their failed attempts, waiting for a retry.
    unsaved: VecDeque<(Unsaved, u32)>,
    /// Set when a command could not reach the engine, so the loop treats it as failed.
    engine_unreachable: bool,
    /// When the last generation was interrupted, so a repeated Esc does not quit.
    interrupted_at: Option<Instant>,
    pointer: pointer::Pointer,
    /// Whether to wrap links in OSC 8 sequences, so the terminal can open them.
    hyperlinks: bool,
    /// The open tabs, drawn as a bar once there are two, and which one is shown.
    tab_labels: Vec<tabs::Label>,
    current_tab: usize,
    /// What a key or `/tab` asked for, which the loop carries out after the event.
    tab_request: Option<tabs::Request>,
    /// Set when a reply reaches this session while its tab is in the background.
    unread: bool,
    /// Set when an approval reaches this session while its tab is in the background.
    waiting: bool,
}

struct TranscriptLayout {
    generation: u64,
    width: u16,
    rows: Vec<Line<'static>>,
    marks: Vec<Mark>,
    links: Vec<Link>,
    messages: Vec<MessageLayout>,
    /// The hash and rows of each message or loose line, so the next layout can reuse them.
    blocks: Vec<(u64, Range<usize>)>,
    /// How many blocks the last layout wrapped rather than reused.
    #[cfg_attr(not(test), allow(dead_code))]
    wrapped: usize,
    hovered_message: Option<usize>,
    hovered_rows: Option<Rows>,
}

/// Where one message sits in the wrapped rows and in the transcript text, so hovering
/// re-wraps only that message.
struct MessageLayout {
    rows: Range<usize>,
    title: Range<usize>,
    body: Range<usize>,
    is_user: bool,
    is_system: bool,
}

struct TranscriptViewport<'a> {
    rows: &'a [&'a Line<'static>],
}

impl Widget for TranscriptViewport<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        for (offset, row) in self.rows.iter().take(area.height as usize).enumerate() {
            buffer.set_line(area.x, area.y.saturating_add(offset as u16), row, area.width);
        }
    }
}

#[derive(Clone, Copy)]
struct ScrollState {
    offset: usize,
    content_rows: usize,
    viewport_rows: usize,
    follow_end: bool,
}

impl Default for ScrollState {
    fn default() -> Self {
        Self { offset: 0, content_rows: 0, viewport_rows: 0, follow_end: true }
    }
}

impl ScrollState {
    fn set_extent(&mut self, content_rows: usize, viewport_rows: usize) {
        self.content_rows = content_rows;
        self.viewport_rows = viewport_rows;

        let max_offset = self.max_offset();

        if self.follow_end {
            self.offset = max_offset;
        } else {
            self.offset = self.offset.min(max_offset);
            self.follow_end = self.offset == max_offset;
        }
    }

    fn scroll_up(&mut self, rows: usize) {
        if self.max_offset() > 0 {
            self.follow_end = false;
            self.offset = self.offset.saturating_sub(rows);
        }
    }

    fn scroll_down(&mut self, rows: usize) {
        self.offset = self.offset.saturating_add(rows).min(self.max_offset());
        self.follow_end = self.offset == self.max_offset();
    }

    fn page_up(&mut self) {
        self.scroll_up(self.page_rows());
    }

    fn page_down(&mut self) {
        self.scroll_down(self.page_rows());
    }

    fn follow_latest(&mut self) {
        self.follow_end = true;
        self.offset = self.max_offset();
    }

    fn ensure_visible(&mut self, row: usize) {
        if self.viewport_rows == 0 {
            self.follow_latest();
            return;
        }

        let viewport_end = self.offset.saturating_add(self.viewport_rows);

        if row < self.offset {
            self.offset = row;
        } else if row >= viewport_end {
            self.offset = row.saturating_add(1).saturating_sub(self.viewport_rows);
        }

        self.offset = self.offset.min(self.max_offset());
        self.follow_end = self.offset == self.max_offset();
    }

    /// Puts ROW at the top, or as near to it as the end of the content allows.
    fn show_from(&mut self, row: usize) {
        self.offset = row.min(self.max_offset());
        self.follow_end = self.offset == self.max_offset();
    }

    fn page_rows(&self) -> usize {
        self.viewport_rows.saturating_sub(1).max(1)
    }

    fn max_offset(&self) -> usize {
        self.content_rows.saturating_sub(self.viewport_rows)
    }
}

/// Where a found message starts, counted from the start of the untrimmed transcript, and the
/// size it was last brought into view at.
struct Found {
    start: usize,
    shown: Option<(u16, u16)>,
}

struct PendingInteraction {
    session: String,
    input: String,
    output: String,
    system: bool,
    user_message_persisted: bool,
}

struct SavedInteraction {
    session: String,
    input: String,
    output: String,
    user_message_persisted: bool,
    user_message_id: String,
    assistant_message_id: String,
    /// Messages from elsewhere counted when this window saved the user line, kept for when
    /// the reply line is saved on a later attempt; None when the engine saved the user line.
    counted: Option<usize>,
}

struct SavedSystemMessage {
    session: String,
    id: String,
    text: String,
}

/// A finished reply or notice that the daemon has not saved yet.
enum Unsaved {
    Interaction(SavedInteraction),
    System(SavedSystemMessage),
}

pub(super) struct ModelOptions {
    pub(super) plugin: String,
    pub(super) model: String,
    pub(super) model_override: Option<String>,
}

/// Asks the daemon for REQUEST away from the loop, so a slow provider never holds up a key.
fn ask<C, F>(
    replies: &mpsc::UnboundedSender<menu::Loaded>,
    home: &str,
    ticket: u64,
    request: menu::Request,
    host: C,
) where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = krabb_core::Result<serde_json::Value>> + Send + 'static,
{
    let (method, params) = match &request {
        menu::Request::Settings => ("settings.read", serde_json::json!({})),

        menu::Request::Search(query) => (
            "session.search",
            serde_json::json!({"query": query, "prefix": crate::tui_session_id("")}),
        ),

        menu::Request::Models(models) => {
            ("model.list", serde_json::json!({"plugin": models.provider}))
        }
    };

    let reply = host(home.to_owned(), method.into(), params);
    let replies = replies.clone();

    tokio::spawn(async move {
        let result = reply.await;
        let _ = replies.send(menu::Loaded { ticket, request, result });
    });
}

/// Runs the TUI until the person quits, returning why it closed when they did not choose to.
pub async fn run<C, F>(
    output: File,
    home: String,
    model_options: ModelOptions,
    session: String,
    name: String,
    host: C,
) -> krabb_core::Result<Option<String>>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy + Send + Sync + 'static,
    F: std::future::Future<Output = krabb_core::Result<serde_json::Value>> + Send + 'static,
{
    let ModelOptions { plugin, mut model, model_override } = model_options;

    host(home.clone(), "session.ensure".into(), serde_json::json!({"id": session, "model": model}))
        .await?;

    if let Some(model) = model_override {
        host(
            home.clone(),
            "session.model".into(),
            serde_json::json!({"id": session, "model": model}),
        )
        .await?;
    }

    let initial_session = load_session(&home, &session, host).await?;
    let model_available = crate::has_capability(&home, "model");
    let command_options = command_options(&home, model_available);
    let mut terminal = Terminal::new(CrosstermBackend::new(output.try_clone()?))?;
    let _guard = TerminalGuard::enter(output)?;
    execute!(terminal.backend_mut(), terminal::Clear(terminal::ClearType::All))?;

    let preferences_path = super::data::plugin_file(&home, "tui", "preferences.toml");

    let preferences = krabb_file::load(&preferences_path, 16 * 1024)
        .ok()
        .flatten()
        .and_then(|bytes| toml::from_str::<TuiPreferences>(&String::from_utf8_lossy(&bytes)).ok())
        .unwrap_or_default();

    let statusline = preferences.statusline;
    let typewriter = preferences.typewriter;
    let checklist_hidden = preferences.checklist_hidden;
    // Old terminals print escape sequences they do not know, so they get neither colors nor
    // OSC 8 links.
    let plain_terminal =
        std::env::var("TERM").is_ok_and(|term| matches!(term.as_str(), "dumb" | "mono" | "vt100"));
    let theme_enabled = std::env::var("KRABB_TUI_THEME").as_deref() != Ok("off")
        && std::env::var_os("NO_COLOR").is_none()
        && !plain_terminal;
    let history_path = super::data::plugin_file(&home, "tui", "history.json");
    let history = super::data::load_history(&history_path);

    let mut live = Live::new(spawn_engine(&home, &plugin, &model, &session, host));

    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let event_cancelled = Arc::clone(&cancelled);

    let event_thread = thread::spawn(move || {
        let mut started = false;

        while !event_cancelled.load(Ordering::Relaxed) {
            if event::poll(Duration::from_millis(100)).unwrap_or(false) {
                let Ok(event) = event::read() else { break };

                let mut events = vec![event];

                // Windows consoles deliver a paste as a burst of keys rather than a paste event.
                // Keys typed before the TUI started arrive together too, so they stay keys.
                if cfg!(windows) {
                    burst(&mut events);

                    if started {
                        events = coalesce(events);
                    }
                }

                started = true;

                if events.into_iter().any(|event| event_tx.send(event).is_err()) {
                    break;
                }
            }
        }
    });

    let default_workspace = crate::workspace_root(&home, None).display().to_string();
    let workspace = initial_session.workspace.clone().unwrap_or_else(|| default_workspace.clone());

    let mut app = App {
        status: "Ready".into(),
        transcript: render_messages(&initial_session.messages, &name),
        session: initial_session.id,
        model: display_model(&initial_session.model, model_available),
        model_available,
        context_usage: initial_session.context_usage,
        statusline_started: Some(Instant::now()),
        command_options,
        history,
        history_path: Some(history_path),
        workspace,
        session_working: initial_session.working,
        default_workspace,
        name,
        statusline,
        preferences_path,
        typewriter,
        checklist_hidden,
        theme_enabled,
        hyperlinks: !plain_terminal,
        generation_message: random_generation_message(),
        ..App::default()
    };

    app.dismiss_approvals();

    let (background_tx, mut background_rx) = mpsc::unbounded_channel();
    let tabs_path = super::data::plugin_file(&home, "tui", "tabs.json");
    let last_session_path = super::data::plugin_file(&home, "tui", "last-session.json");
    let mut background_refresh = tokio::time::interval(BACKGROUND_REFRESH_INTERVAL);

    background_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut open_tabs = parked::Tabs::new(background_tx);

    if let Some(saved) = tabs::load(&tabs_path) {
        open_tabs.restore(saved, &app, &home, &plugin, &model, host).await;
    }

    let (menu_tx, mut menu_rx) = mpsc::unbounded_channel();

    // The checklist loads beside the first frame, which never waits for it.
    ask(&menu_tx, &home, app.menu_ticket, menu::Request::Settings, host);

    let mut buffer = [0_u8; 4096];
    let mut quit = false;
    let mut closed = None;
    let mut session_refresh = tokio::time::interval(SESSION_REFRESH_INTERVAL);
    let mut generation_refresh = tokio::time::interval(GENERATION_FRAME_INTERVAL);
    let mut statusline_refresh = tokio::time::interval(STATUSLINE_SCROLL_INTERVAL);
    generation_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    statusline_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    session_refresh.tick().await;
    generation_refresh.tick().await;
    statusline_refresh.tick().await;

    let mut redraw = true;

    while !quit {
        if let Some(request) = app.menu_request.take() {
            ask(&menu_tx, &home, app.menu_ticket, request, host);
        }

        if let Some(chosen) = app.chosen_model.take() {
            model = chosen;
        }

        if let Some(request) = app.tab_request.take() {
            open_tabs
                .carry_out(
                    request,
                    &mut app,
                    &mut live,
                    &mut background_rx,
                    &home,
                    &plugin,
                    &model,
                    host,
                )
                .await;

            let _ = tabs::save(&tabs_path, &open_tabs.saved(&app));

            // Every tab's engine names its session as the last one when it starts, so the
            // tab shown says so again.
            let _ = super::data::save_last_session(&last_session_path, &app.session);
        }

        if open_tabs.dedupe(&mut app, &mut live, &mut background_rx, &home, host).await {
            let _ = tabs::save(&tabs_path, &open_tabs.saved(&app));
        }

        app.tab_labels = open_tabs.labels(&app);
        app.current_tab = open_tabs.current;

        if redraw {
            execute!(terminal.backend_mut(), terminal::BeginSynchronizedUpdate)?;

            let drawn = terminal.draw(|frame| draw(frame, &mut app)).map(|_| ());

            execute!(terminal.backend_mut(), terminal::EndSynchronizedUpdate)?;
            drawn?;
        }

        redraw = true;

        tokio::select! {
            event = event_rx.recv() => {
                if event.is_none() {
                    closed = Some(INPUT_CLOSED.to_owned());
                    quit = true;
                }

                let mut next = event;
                let mut handled = 0;
                let mut moved_only = true;

                while let Some(event) = next.take() {
                    moved_only &= is_mouse_motion(&event);

                    if submits(&event, &app) {
                        retry_unsaved(&home, &mut app, host).await;
                    }

                    if ((app.pointer.selection.is_some() || app.menu.is_some()) && is_escape(&event))
                        || !interrupt_generation(&event, &mut app, &live.interrupt_tx)
                    {
                        quit = handle_event(event, &mut app, &mut live.command_tx, live.engine_finished).await?;
                    }

                    if let Some(text) = app.pointer.copy.take() {
                        let clipboard = &mut app.pointer.clipboard;

                        app.pointer.notice = Some(copy::copy(
                            &text,
                            terminal.backend_mut(),
                            |text| copy::system(clipboard, text),
                            Instant::now(),
                        ));
                    }

                    if std::mem::take(&mut app.engine_unreachable) {
                        live.engine.abort();
                    }

                    persist_pending(&home, &mut app, host).await;

                    if app.statusline_changed {
                        save_preferences(
                            &app.preferences_path,
                            app.statusline,
                            app.typewriter,
                            app.checklist_hidden,
                        )?;

                        app.statusline_changed = false;
                    }

                    handled += 1;

                    // Keys after a tab key belong to the tab it shows, so the batch ends there.
                    if !quit && handled < EVENT_BATCH && app.tab_request.is_none() {
                        next = event_rx.try_recv().ok();
                    }
                }

                redraw = !moved_only || app.hover_changed();
            }

            session = live.session_rx.recv(), if live.session_events_open => {
                match session {
                    Some(session) => app.apply_session(session),
                    None => live.session_events_open = false,
                }
            }

            _ = session_refresh.tick(), if !app.generation_active && !app.compaction_active => {
                let session_id = app.session.clone();

                let known = app
                    .session_revision
                    .as_ref()
                    .filter(|(id, _)| *id == session_id)
                    .map(|(_, revision)| revision.clone());

                if let Ok(Some((session, revision))) =
                    poll_session(&home, &session_id, known, host).await
                {
                    let startable = !session.working && !session.queue.is_empty();

                    if app.refresh_session(session) {
                        app.session_revision = revision.map(|revision| (session_id, revision));
                    }

                    if startable {
                        let _ = live.wake_tx.send(());
                    }
                }

                retry_unsaved(&home, &mut app, host).await;
            }

            event = live.engine_event_rx.recv(), if live.engine_events_open => {
                match event {
                    Some(event) => {
                        let interactions = app.apply_engine_event(event);

                        persist_interactions(&home, &mut app, interactions, host).await;
                    }

                    None => live.engine_events_open = false,
                }

                persist_pending(&home, &mut app, host).await;
            }

            _ = tokio::time::sleep(TYPEWRITER_INTERVAL), if app.revealing() =>
            {
                app.reveal_next();
            }

            _ = generation_refresh.tick(), if app.generation_active || app.compaction_active => {
                // Keep the waiting-message glow moving smoothly.
            }

            _ = statusline_refresh.tick() => {}

            Some(loaded) = menu_rx.recv() => app.menu_loaded(loaded),

            _ = background_refresh.tick() => {
                // Steps done in another terminal tick off here while the list is on screen.
                if app.open_steps().is_some() && app.menu.is_none() {
                    ask(&menu_tx, &home, app.menu_ticket, menu::Request::Settings, host);
                }

                redraw = open_tabs.poll(&home, host).await;
            }

            incoming = background_rx.recv() => {
                // A background tab redraws the window only when its mark in the bar changes.
                redraw = match incoming {
                    Some((id, incoming)) => open_tabs.route(id, incoming, &mut app, &home, host).await,
                    None => false,
                };
            }

            result = live.output_rx.read(&mut buffer), if !live.engine_finished => {
                match result {
                    Ok(0) => {
                        live.engine_finished = true;
                        app.generation_active = false;
                        app.compaction_active = false;
                        app.reply_pending = false;
                        app.reply_system = false;
                        app.settle();
                        app.pending_model = None;
                        app.pending_workspace = None;
                        app.pending_clear = false;
                        app.context_output.clear();

                        let failure = match (&mut live.engine).await {
                            Ok(Ok(())) => None,
                            Ok(Err(error)) => Some(error.to_string()),
                            Err(error) => Some(error.to_string()),
                        };

                        if let Some(error) = failure {
                            live.session_events_open = false;
                            live.engine_events_open = false;

                            live.reconnect_at = app
                                .engine_failed(&error)
                                .map(|delay| tokio::time::Instant::now() + delay);

                            continue;
                        }

                        app.status = "Session ended".into();
                        persist_pending(&home, &mut app, host).await;

                        let interactions = app.finish_interactions();

                        persist_interactions(&home, &mut app, interactions, host).await;
                    }

                    Ok(count) => {
                        app.engine_ready();

                        let text = live.decoder.text(&buffer[..count]);
                        let interactions = app.push_assistant_output(text);

                        persist_interactions(&home, &mut app, interactions, host).await;
                    }

                    Err(error) => {
                        let message = format!("\nOutput error: {error}");
                        app.capture_interaction_output(&message);
                        app.push_output(message);
                        live.engine.abort();
                        live.engine_finished = true;
                        app.generation_active = false;
                        app.compaction_active = false;
                        app.reply_pending = false;
                        app.settle();

                        persist_pending(&home, &mut app, host).await;

                        let interactions = app.finish_interactions();

                        persist_interactions(&home, &mut app, interactions, host).await;
                    }
                }
            }

            _ = sleep_until(live.reconnect_at), if live.engine_finished && live.reconnect_at.is_some() => {
                live.reconnect_at = None;

                live = Live::new(spawn_engine(&home, &plugin, &model, &app.session, host));
            }
        }
    }

    if !live.engine_finished {
        app.exiting = true;
        terminal.draw(|frame| draw(frame, &mut app))?;
        let _ = live.command_tx.write_all(b"/quit\n").await;

        if timeout(Duration::from_secs(2), &mut live.engine).await.is_err() {
            live.engine.abort();
            let _ = live.engine.await;
        }

        while let Ok(event) = live.engine_event_rx.try_recv() {
            match event {
                crate::EngineEvent::AssistantText(text) => {
                    let interactions = app.push_assistant_text(text);

                    persist_interactions(&home, &mut app, interactions, host).await;
                }

                crate::EngineEvent::SystemText(text) => app.push_system_output(&text),

                crate::EngineEvent::RequestFailed(text) => app.push_request_failure(&text),

                crate::EngineEvent::AssistantFinished => {
                    app.finish_streamed_interactions();
                }

                crate::EngineEvent::InputQueued { input, receipt } => {
                    app.queued_input(&input, &receipt, false)
                }

                crate::EngineEvent::InputRejected { input, reason } => {
                    app.queued_input(&input, &reason, true)
                }

                crate::EngineEvent::Queue(queue) => app.queue = queue,

                crate::EngineEvent::QueueStarted { .. } => {}

                crate::EngineEvent::ControlNotice(text) => app.push_control_notice(&text),

                crate::EngineEvent::SystemNotice(text) => app.push_system(&text),

                crate::EngineEvent::ProviderMissing { notice, .. } => app.push_system(&notice),

                crate::EngineEvent::Approval { id, summary, notice, life } => {
                    app.issued.insert(id, Issued { summary, life });
                    app.push_system(&notice);
                }

                crate::EngineEvent::Progress(text) => app.push_progress(&text),

                crate::EngineEvent::Status(text) => app.push_status(&text),

                crate::EngineEvent::DraftDiscarded => app.discard_draft(),

                crate::EngineEvent::DraftReplaced(text) => {
                    let interactions = app.replace_draft(text);

                    persist_interactions(&home, &mut app, interactions, host).await;
                }

                crate::EngineEvent::UserSaved(line) => app.mark_user_line_saved(&line),

                crate::EngineEvent::GenerationStarted => {}

                // The saved notice reaches the transcript with the conversation.
                crate::EngineEvent::Unanswered(_) => {}

                crate::EngineEvent::CompactionStarted | crate::EngineEvent::CompactionFinished => {}

                crate::EngineEvent::CommandStarted(_) | crate::EngineEvent::CommandFinished => {}

                crate::EngineEvent::GenerationFinished { .. } => {}
            }
        }

        loop {
            let count = live.output_rx.read(&mut buffer).await?;

            if count == 0 {
                break;
            }

            let text = live.decoder.text(&buffer[..count]);
            let interactions = app.push_assistant_output(text);

            persist_interactions(&home, &mut app, interactions, host).await;
        }

        app.finish_streamed_interactions();
    }

    for (mut unsaved, _) in std::mem::take(&mut app.unsaved) {
        let _ = save(&home, &mut unsaved, None, host).await;
    }

    let _ = tabs::save(&tabs_path, &open_tabs.saved(&app));
    let _ = super::data::save_last_session(&last_session_path, &app.session);
    open_tabs.quit(&mut app, &mut background_rx, &home, host).await;

    cancelled.store(true, Ordering::Relaxed);
    let _ = tokio::task::spawn_blocking(move || event_thread.join()).await;

    drop(crate::attachments::Cleanup(&app.attachments));
    Ok(closed)
}

async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    }
}

type EngineLink = (
    DuplexStream,
    DuplexStream,
    mpsc::UnboundedReceiver<SessionView>,
    mpsc::UnboundedReceiver<crate::EngineEvent>,
    mpsc::UnboundedSender<()>,
    mpsc::UnboundedSender<()>,
    tokio::task::JoinHandle<Result<()>>,
);

/// One session's engine and what the loop knows about it.
struct Live {
    command_tx: tokio::io::DuplexStream,
    output_rx: tokio::io::DuplexStream,
    decoder: decode::Decoder,
    session_rx: mpsc::UnboundedReceiver<SessionView>,
    engine_event_rx: mpsc::UnboundedReceiver<crate::EngineEvent>,
    interrupt_tx: mpsc::UnboundedSender<()>,
    wake_tx: mpsc::UnboundedSender<()>,
    engine: tokio::task::JoinHandle<Result<()>>,
    engine_finished: bool,
    session_events_open: bool,
    engine_events_open: bool,
    reconnect_at: Option<tokio::time::Instant>,
}

impl Live {
    fn new(parts: EngineLink) -> Self {
        let (command_tx, output_rx, session_rx, engine_event_rx, interrupt_tx, wake_tx, engine) =
            parts;

        Self {
            command_tx,
            output_rx,
            decoder: decode::Decoder::default(),
            session_rx,
            engine_event_rx,
            interrupt_tx,
            wake_tx,
            engine,
            engine_finished: false,
            session_events_open: true,
            engine_events_open: true,
            reconnect_at: None,
        }
    }
}

/// Starts the session engine, returning its input, output, events, interrupt, queue wake, and
/// task.
fn spawn_engine<C, F>(home: &str, plugin: &str, model: &str, session: &str, host: C) -> EngineLink
where
    C: Fn(String, String, serde_json::Value) -> F + Copy + Send + Sync + 'static,
    F: std::future::Future<Output = Result<serde_json::Value>> + Send + 'static,
{
    let (command_tx, command_rx) = duplex(16 * 1024);

    let (output_rx, response_tx) = duplex(64 * 1024);
    let (session_tx, session_rx) = mpsc::unbounded_channel();
    let (engine_event_tx, engine_event_rx) = mpsc::unbounded_channel();
    let (interrupt_tx, interrupt_rx) = mpsc::unbounded_channel();
    let (wake_tx, wake_rx) = mpsc::unbounded_channel();

    let engine = tokio::spawn(crate::run_with(
        command_rx,
        response_tx,
        crate::EngineConfig {
            home: home.to_owned(),
            plugin: plugin.to_owned(),
            model: model.to_owned(),
            model_override: None,
            session: session.to_owned(),
        },
        host,
        crate::EngineEvents {
            session: Some(session_tx),
            engine: Some(engine_event_tx),
            streaming_host: Some(crate::daemon_streaming_control),
            stop_after_generation: false,
            wake: Some(wake_rx),
        },
        interrupt_rx,
    ));

    (command_tx, output_rx, session_rx, engine_event_rx, interrupt_tx, wake_tx, engine)
}

pub(super) struct SessionView {
    pub(super) id: String,
    pub(super) model: String,
    pub(super) workspace: Option<String>,
    pub(super) context_usage: Option<krabb_core::types::ContextUsage>,
    pub(super) messages: Vec<Message>,
    pub(super) working: bool,
    pub(super) queue: Vec<crate::queue::Queued>,
}

fn session_display_name(id: &str) -> &str {
    id.strip_prefix("tui-").unwrap_or(id)
}

fn normalize_output(value: String) -> String {
    value.replace("\n> ", "\n").trim_start_matches("> ").trim_end_matches("> ").to_owned()
}

#[cfg(test)]
mod tests;
