#[cfg(test)]
mod budget;
mod copy;
mod highlight;
mod parked;
mod pointer;
mod reconnect;
mod rich;
mod selection;
mod tabs;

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

/// How long the daemon keeps an approval request open.
const APPROVAL_LIFE: Duration = Duration::from_secs(300);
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
        Self { statusline: StatuslineOptions::default(), typewriter: true }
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
    issued: HashMap<String, String>,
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

    fn page_rows(&self) -> usize {
        self.viewport_rows.saturating_sub(1).max(1)
    }

    fn max_offset(&self) -> usize {
        self.content_rows.saturating_sub(self.viewport_rows)
    }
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
    let ModelOptions { plugin, model, model_override } = model_options;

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

                    if (app.pointer.selection.is_some() && is_escape(&event))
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

            _ = background_refresh.tick() => {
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

                        let text = String::from_utf8_lossy(&buffer[..count]).into_owned();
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

                crate::EngineEvent::Approval { id, summary, notice } => {
                    app.issued.insert(id, summary);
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

            let text = String::from_utf8_lossy(&buffer[..count]).into_owned();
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

async fn load_session<C, F>(home: &str, id: &str, host: C) -> Result<SessionView>
where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    load_session_snapshot(home, id, host).await
}

async fn load_session_snapshot<C, F>(home: &str, id: &str, host: C) -> Result<SessionView>
where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let value = host(home.to_owned(), "session.get".into(), serde_json::json!({"id": id})).await?;

    session_view(id, &value)
}

/// Fetches the session only when it changed since KNOWN, returning it with its new revision.
async fn poll_session<C, F>(
    home: &str,
    id: &str,
    known: Option<String>,
    host: C,
) -> Result<Option<(SessionView, Option<String>)>>
where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let params = serde_json::json!({"id": id, "revision": known});
    let value = host(home.to_owned(), "session.get".into(), params).await?;

    if value["unchanged"] == true {
        return Ok(None);
    }

    let revision = value["revision"].as_str().map(str::to_owned);

    Ok(Some((session_view(id, &value)?, revision)))
}

fn session_view(id: &str, value: &serde_json::Value) -> Result<SessionView> {
    let model = value["model"]
        .as_str()
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("Session has no model configured.".into()))?
        .to_owned();

    let messages = serde_json::from_value(value["messages"].clone())?;
    let workspace = value["workspace"].as_str().map(str::to_owned);
    let context_usage = serde_json::from_value(value["context_usage"].clone()).ok().flatten();
    let working = value["status"] == "working" || value["inflight"] == true;
    let queue = crate::queue::parse(value);

    Ok(SessionView { id: id.to_owned(), model, workspace, context_usage, messages, working, queue })
}

/// Saves INTERACTION, marking its user line saved first, so a retry appends only the rest.
async fn persist_interaction<C, F>(
    home: &str,
    interaction: &mut SavedInteraction,
    after: Option<&str>,
    host: C,
) -> Result<usize>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    if !interaction.user_message_persisted {
        let message = Message {
            id: interaction.user_message_id.clone(),
            session: interaction.session.clone(),
            role: Role::User,
            sender: Some("tui".to_owned()),
            content: vec![krabb_core::types::Content::Text {
                text: bounded_interaction_text(&interaction.input),
            }],
        };

        interaction.counted = Some(append_message(home, message, after, host).await?);
        interaction.user_message_persisted = true;
    }

    let output = if interaction.output.is_empty() {
        "No response was produced."
    } else {
        interaction.output.as_str()
    };

    let message = Message {
        id: interaction.assistant_message_id.clone(),
        session: interaction.session.clone(),
        role: Role::Assistant,
        sender: interaction.output.is_empty().then(|| krabb_core::types::SYSTEM.to_owned()),
        content: vec![krabb_core::types::Content::Text { text: bounded_interaction_text(output) }],
    };

    // The reply follows the user line, so anything between them also came from elsewhere. The
    // engine saves a prompt's user line under an identity this window never learns, so then the
    // reply counts from the last message seen, less that one line of its own.
    match interaction.counted {
        Some(counted) => {
            let between =
                append_message(home, message, Some(&interaction.user_message_id), host).await?;

            Ok(counted + between)
        }

        None => Ok(append_message(home, message, after, host).await?.saturating_sub(1)),
    }
}

/// Saves MESSAGE, and returns how many messages arrived after AFTER, the last this window saw.
async fn append_message<C, F>(
    home: &str,
    message: Message,
    after: Option<&str>,
    host: C,
) -> Result<usize>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let params = serde_json::json!({"id": message.session, "message": message, "after": after});
    let saved = host(home.to_owned(), "session.append".into(), params).await?;

    Ok(saved["concurrent"].as_u64().unwrap_or_default() as usize)
}

async fn save<C, F>(
    home: &str,
    unsaved: &mut Unsaved,
    after: Option<&str>,
    host: C,
) -> Result<usize>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let saved = match unsaved {
        Unsaved::Interaction(interaction) => {
            return persist_interaction(home, interaction, after, host).await;
        }

        Unsaved::System(saved) => saved,
    };

    let message = Message {
        id: saved.id.clone(),
        session: saved.session.clone(),
        role: Role::Assistant,
        sender: Some(krabb_core::types::SYSTEM.into()),
        content: vec![krabb_core::types::Content::Text { text: saved.text.clone() }],
    };

    append_message(home, message, after, host).await
}

impl Unsaved {
    fn session(&self) -> &str {
        match self {
            Unsaved::Interaction(interaction) => &interaction.session,
            Unsaved::System(message) => &message.session,
        }
    }

    /// The last message it saves, which this window has then seen.
    fn last(&self) -> &str {
        match self {
            Unsaved::Interaction(interaction) => &interaction.assistant_message_id,
            Unsaved::System(message) => &message.id,
        }
    }
}

/// Saves UNSAVED, or keeps it for a later retry, so a daemon restart or a busy session never
/// closes the window. A refusal because the session is busy does not use up an attempt.
async fn save_or_keep<C, F>(home: &str, app: &mut App, mut unsaved: Unsaved, attempts: u32, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    // Saves run in order and each moves `seen` past itself, so the count names only messages
    // from other interfaces, never this window's own earlier replies.
    let here = unsaved.session() == app.session;
    let after = app.seen.clone().filter(|_| here);

    let error = match save(home, &mut unsaved, after.as_deref(), host).await {
        Ok(count) => {
            if here {
                app.seen = Some(unsaved.last().to_owned());
            }

            // A status rather than a transcript line, since the next snapshot redraws the
            // transcript, which then shows those messages in their order.
            if count > 0 {
                app.status = concurrent(count);
            }

            return;
        }

        Err(error) => error,
    };

    // Another message holds this one's identity, so it is saved as a new message instead.
    if error.to_string().contains(krabb_core::types::MESSAGE_CONFLICT) {
        app.reidentify(&mut unsaved);
        app.status = REIDENTIFIED.into();
    }

    let busy = error.to_string().contains(krabb_core::types::SESSION_BUSY);

    app.keep_unsaved(unsaved, attempts.saturating_add(u32::from(!busy)));
}

/// Saves each of UNSAVED in order, behind any earlier saves still waiting for a retry.
async fn persist_all<C, F>(home: &str, app: &mut App, unsaved: Vec<Unsaved>, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    for item in unsaved {
        if app.unsaved.is_empty() {
            save_or_keep(home, app, item, 0, host).await;
        } else {
            app.keep_unsaved(item, 0);
        }
    }
}

async fn persist_interactions<C, F>(
    home: &str,
    app: &mut App,
    interactions: Vec<SavedInteraction>,
    host: C,
) where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let unsaved = interactions.into_iter().map(Unsaved::Interaction).collect();

    persist_all(home, app, unsaved, host).await;
}

async fn persist_pending<C, F>(home: &str, app: &mut App, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let interactions = app.take_persistable_interactions().into_iter().map(Unsaved::Interaction);
    let messages = app.take_persistable_system_messages().into_iter().map(Unsaved::System);
    let unsaved = interactions.chain(messages).collect();

    persist_all(home, app, unsaved, host).await;
}

/// Whether EVENT sends a prompt while earlier saves wait, so they are tried first and the
/// prompt is not saved ahead of them.
fn submits(event: &Event, app: &App) -> bool {
    let Event::Key(key) = event else {
        return false;
    };

    let first = app.input.iter().find(|character| !character.is_whitespace());

    key.kind == KeyEventKind::Press
        && key.code == KeyCode::Enter
        && !key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
        && !app.unsaved.is_empty()
        && first.is_some_and(|character| !matches!(character, '/' | '!'))
}

/// Retries the saves the daemon refused, once nothing runs in the session.
async fn retry_unsaved<C, F>(home: &str, app: &mut App, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    if app.generation_active || app.compaction_active || app.reply_pending || app.session_working {
        return;
    }

    for (unsaved, attempts) in std::mem::take(&mut app.unsaved) {
        if app.unsaved.is_empty() {
            save_or_keep(home, app, unsaved, attempts, host).await;
        } else {
            app.keep_unsaved(unsaved, attempts);
        }
    }
}

fn bounded_interaction_text(text: &str) -> String {
    if text.len() <= INTERACTION_LIMIT {
        return text.to_owned();
    }

    let mut end = INTERACTION_LIMIT - "\n[history entry truncated]".len();

    while !text.is_char_boundary(end) {
        end -= 1;
    }

    format!("{}\n[history entry truncated]", &text[..end])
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

fn display_model(model: &str, model_available: bool) -> String {
    if model_available { model.into() } else { "unset".into() }
}

/// The text of CONTENT as shown. An attachment the text already names, as in `[Image #1]`, is
/// left out together with its label, since the reader sees it where they placed it.
fn message_body(content: &[krabb_core::types::Content]) -> String {
    use krabb_core::types::Content;

    let typed = match content.first() {
        Some(Content::Text { text }) => text.as_str(),
        _ => "",
    };

    let mut parts = Vec::new();
    let mut hiding = false;

    for (index, item) in content.iter().enumerate() {
        // An attachment may arrive as several items, so everything up to the next label is its.
        if let Content::Text { text } = item
            && index > 0
            && is_label(text)
        {
            hiding = typed.contains(text.as_str());
        }

        let text = item.render();

        if !hiding && !text.is_empty() {
            parts.push(text);
        }
    }

    parts.join("\n")
}

/// Whether TEXT is an attachment label such as `[Image #1]`.
fn is_label(text: &str) -> bool {
    let Some((kind, number)) = text.strip_prefix('[').and_then(|rest| rest.split_once(" #")) else {
        return false;
    };

    matches!(kind, "Image" | "File" | "Audio")
        && number.strip_suffix(']').is_some_and(|number| number.parse::<usize>().is_ok())
}

fn render_messages(messages: &[Message], name: &str) -> String {
    let mut transcript = String::new();

    for message in messages {
        let timestamp = message_timestamp(&message.id);
        let terminal_system = message.id.starts_with("tui-system-")
            || message.sender.as_deref() == Some(krabb_core::types::SYSTEM);
        let label = match &message.role {
            Role::Assistant if terminal_system => format_role_label("System", timestamp.as_deref()),
            Role::User => format_role_label("You", timestamp.as_deref()),
            Role::Assistant => format_role_label(name, timestamp.as_deref()),

            Role::Tool => {
                format_role_label(message.sender.as_deref().unwrap_or("Tool"), timestamp.as_deref())
            }

            Role::System => format_role_label("System", timestamp.as_deref()),
        };

        let body = message_body(&message.content);

        if body.is_empty() {
            continue;
        }

        transcript.push_str(&label);
        transcript.push('\n');
        transcript.push_str(&body);
        transcript.push_str("\n\n");
    }

    transcript
}

fn format_role_label(label: &str, timestamp: Option<&str>) -> String {
    timestamp.map_or_else(|| label.to_owned(), |timestamp| format!("{label} | {timestamp}"))
}

fn message_timestamp(id: &str) -> Option<String> {
    let parts = id.split('-').collect::<Vec<_>>();
    let timestamp = match parts.as_slice() {
        ["tui", "user", timestamp, ..]
        | ["tui", "assistant", timestamp, ..]
        | ["schedule", "user", timestamp, ..]
        | ["schedule", "assistant", timestamp, ..] => *timestamp,
        ["tui", "system", "command", timestamp, ..]
        | ["tui", "system", "assistant", timestamp, ..]
        | ["tui", "interaction", "user", timestamp, ..]
        | ["tui", "interaction", "assistant", timestamp, ..] => *timestamp,
        ["tui", "system", "interaction", "assistant", timestamp, ..]
        | ["tui", "system", "notice", timestamp, ..]
        | ["schedule", "notice", "at", timestamp, ..]
        | ["task", "notice", "at", timestamp, ..]
        | ["job", "notice", "at", timestamp, ..]
        | ["progress", "at", timestamp, ..] => *timestamp,
        _ => return None,
    };

    let digits = timestamp.len();

    if digits < 13 || !timestamp.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let timestamp = timestamp.parse::<u128>().ok()?;

    let seconds = match digits {
        19.. => timestamp / 1_000_000_000,
        16..=18 => timestamp / 1_000_000,
        13..=15 => timestamp / 1_000,
        _ => return None,
    };

    super::date::format_datetime(u64::try_from(seconds).ok()?)
}

fn current_timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());

    super::date::format_datetime(seconds).unwrap_or_else(|| "time unavailable".into())
}

const GENERATION_MESSAGES: &[&str] = &[
    "The Krabb is consulting the tide charts...",
    "The Krabb is pinching the problem from both sides...",
    "The Krabb is rearranging its tiny thoughts...",
    "The Krabb is checking its shell for inspiration...",
    "The Krabb is scuttling toward an answer...",
    "The Krabb is asking the sea what it thinks...",
    "The Krabb is weighing the evidence...",
    "The Krabb is tracing the thread...",
    "The Krabb is lining up the possibilities...",
    "The Krabb is turning the question over...",
    "The Krabb is checking each assumption...",
    "The Krabb is sorting signal from noise...",
    "The Krabb is mapping the way forward...",
    "The Krabb is testing a few ideas...",
    "The Krabb is untangling the tricky part...",
    "The Krabb is taking a closer look...",
    "The Krabb is connecting the scattered clues...",
    "The Krabb is comparing possible answers...",
    "The Krabb is giving the details another pass...",
    "The Krabb is following the logic through...",
    "The Krabb is thinking through the edge cases...",
    "The Krabb is finding the shape of the answer...",
    "The Krabb is checking that the pieces fit...",
    "The Krabb is narrowing things down...",
    "The Krabb is preparing a thoughtful reply...",
];

const COMPACTION_MESSAGES: &[&str] = &[
    "The Krabb is tidying up the conversation...",
    "The Krabb is folding the earlier turns into a summary...",
    "The Krabb is packing away the older messages...",
    "The Krabb is keeping the useful bits close...",
    "The Krabb is making room for what comes next...",
];

fn random_generation_message() -> &'static str {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos() as usize);

    GENERATION_MESSAGES[seed % GENERATION_MESSAGES.len()]
}

fn random_compaction_message(previous: &str) -> &'static str {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos() as usize);

    let mut index = seed % COMPACTION_MESSAGES.len();

    if COMPACTION_MESSAGES[index] == previous {
        index = (index + 1) % COMPACTION_MESSAGES.len();
    }

    COMPACTION_MESSAGES[index]
}

fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();

    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

async fn send_command<W>(command_tx: &mut W, encoded: &str) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    command_tx.write_all(encoded.as_bytes()).await?;
    command_tx.write_all(b"\n").await
}

fn is_escape(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind == KeyEventKind::Press && key.code == KeyCode::Esc)
}

fn interrupt_generation(
    event: &Event,
    app: &mut App,
    interrupt_tx: &mpsc::UnboundedSender<()>,
) -> bool {
    if !is_escape(event) || !app.generation_active {
        return false;
    }

    if !app.interrupt_requested {
        let _ = interrupt_tx.send(());

        app.interrupt_requested = true;
        app.status = "Interrupting generation".into();
    }

    true
}

const TUI_COMMANDS: &[(&str, &str)] = &[
    ("/help", "Show the commands you can use here."),
    ("/history list", "List your recent inputs."),
    ("/history clear", "Clear your saved inputs."),
    ("/history help", "Show the input history commands."),
    ("/status", "Show the health of Krabb and its plugins."),
    ("/task", "List saved tasks."),
    ("/task pause <id>", "Pause a task."),
    ("/task resume <id>", "Resume a paused task."),
    ("/task cancel <id>", "Cancel a task."),
    ("/task approve <id>", "Approve a task's pending action."),
    ("/task deny <id>", "Deny a task's pending action."),
    ("/task steer <id> <instruction>", "Give a task new instructions."),
    ("/task defer <id> <time> <timezone>", "Run a task later."),
    ("/task extend <id> <minutes>", "Give a task more time."),
    ("/plugin", "List installed plugins, by page."),
    ("/session help", "Show session commands."),
    ("/session list", "List sessions, by page."),
    ("/session create <id>", "Create and switch to a session."),
    ("/session switch <id>", "Switch to a saved session."),
    ("/session rename <new-id>", "Rename the active session."),
    ("/session archive <id>", "Archive saved sessions."),
    ("/session archive --all", "Archive every saved session."),
    ("/session unarchive <id>", "Restore archived sessions."),
    ("/session unarchive --all", "Restore every archived session."),
    ("/session delete <id>", "Delete sessions for good; --deep also deletes their data."),
    ("/session delete --all", "Delete every session for good."),
    ("/new <id>", "Create and switch to a session."),
    ("/tab new", "Open a new session, or the one named, in a tab."),
    ("/tab close", "Close this tab, or the tab numbered."),
    ("/tab next", "Show the next tab."),
    ("/tab prev", "Show the previous tab."),
    ("/tab <n>", "Show the tab with this number."),
    ("/tab <name>", "Show the tab with this session."),
    ("/workspace", "Show this session's workspace folder."),
    ("/workspace <path>", "Set this session's workspace folder."),
    ("/workspace reset", "Use the default workspace folder again."),
    ("/clear", "Clear this session's conversation."),
    ("/statusline", "Choose the statusline details."),
    ("/statusline reset", "Restore the default statusline."),
    ("/animation", "Show the typewriter animation setting."),
    ("/animation on", "Turn the typewriter animation on."),
    ("/animation off", "Turn the typewriter animation off."),
    ("/attach <path>", "Attach an image, PDF, text, or audio file to the next message."),
    ("/quit", "Leave the TUI."),
    ("/exit", "Leave the TUI."),
];

fn command_options(home: &str, has_model: bool) -> Vec<(&'static str, &'static str)> {
    let mut commands = TUI_COMMANDS.to_vec();

    if has_model {
        commands.extend(crate::MODEL_COMMANDS);
        commands.push(("/compact", "Summarize older messages to free context."));
        commands.extend(crate::HATCH_COMMANDS);
    }

    if crate::has_capability(home, "tool") {
        commands.extend([
            ("/approval", "Show when Krabb asks before acting."),
            ("/approvals", "List actions waiting for approval."),
            ("/queue", "List queued messages."),
            ("/unqueue <position>", "Cancel a queued message before it starts."),
            ("/approve <id>", "Approve a waiting action."),
            ("/always <id>", "Approve, and stop asking for this action here."),
            ("/deny <id>", "Deny a waiting action."),
        ]);
    }

    if crate::has_capability(home, "channel") {
        commands.extend([
            ("/deliveries", "List pending channel deliveries."),
            ("/retry <id>", "Retry a channel delivery."),
            ("/drop <id>", "Drop a channel delivery."),
        ]);
    }

    if crate::has_capability(home, "scheduler") {
        commands.extend([
            ("/schedule help", "Show schedule commands."),
            ("/schedule list", "List schedules and latest outcomes."),
            ("/schedule history <id>", "Show a schedule's run history."),
            ("/schedule add <timing> <text>", "Add a one-time or recurring task."),
            ("/schedule run <id>", "Run a task now."),
            ("/schedule retry <id>", "Retry a paused task."),
            ("/schedule pause <id>", "Pause a task."),
            ("/schedule resume <id>", "Resume a paused task."),
            ("/schedule remove <id>", "Cancel future runs."),
        ]);
    }

    if crate::has_capability(home, "memory") {
        commands.extend([
            ("/memory help", "Show memory commands."),
            ("/memory list", "List memories."),
            ("/memory remember <key>=<value>", "Save a memory for this session."),
            ("/memory forget <key>", "Remove a memory."),
        ]);
    }

    if crate::has_capability(home, "store") {
        commands.push(("/data <operation>", "Manage this session's stored data."));
    }

    commands
}

/// The part of a suggested COMMAND a person types as is: everything before its first
/// placeholder, followed by a space where an argument goes.
fn typeable(command: &str) -> String {
    match command.find(['<', '[']) {
        Some(start) => format!("{} ", command[..start].trim_end()),
        None => command.to_owned(),
    }
}

fn command_suggestions(
    input: &str,
    commands: &[(&'static str, &'static str)],
) -> Option<Vec<(&'static str, &'static str)>> {
    if !input.starts_with('/') || input.contains('\n') {
        return None;
    }

    let matches = commands
        .iter()
        .copied()
        .filter(|(command, _)| command.starts_with(input))
        .collect::<Vec<_>>();

    let exact_command_exists = matches.iter().any(|(command, _)| *command == input);

    (!matches.is_empty() && (!exact_command_exists || input == "/")).then_some(matches)
}

/// Approval prompts in TRANSCRIPT that no later line resolved. A resolution matches the id
/// of the `/approve` or `/deny` sent before it, or the only prompt when none was given.
fn approval_prompts(transcript: &str) -> Option<Vec<String>> {
    let mut requests = Vec::<String>::new();
    let mut answered = None;

    for line in transcript.lines() {
        if let Some(id) = line.strip_prefix("Approve: /approve ") {
            requests.push(id.trim().to_owned());
        } else if let Some(id) = line.strip_prefix("/approve ").or(line.strip_prefix("/deny ")) {
            answered = Some(id.trim().to_owned());
        } else if matches!(line, "Approval accepted." | "Approval denied.") {
            match answered.take() {
                Some(id) => requests.retain(|request| *request != id),
                None if requests.len() == 1 => requests.clear(),

                None => {}
            }
        }
    }

    (!requests.is_empty()).then_some(requests)
}

fn approval_picker(
    id: &str,
    summary: Option<String>,
    selected: usize,
    theme_enabled: bool,
) -> Vec<Line<'static>> {
    let title_style =
        if theme_enabled { Style::default().fg(Color::DarkGray) } else { Style::default() };

    let title = Line::styled("Approval needed", title_style);
    let details = Line::raw(summary.unwrap_or_else(|| format!("Request {id}")));

    let choices = Line::from(vec![
        Span::styled(
            if selected == 0 { "[Approve]" } else { " Approve " },
            if selected == 0 && theme_enabled {
                Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
            } else if selected == 0 {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            },
        ),
        Span::raw("   "),
        Span::styled(
            if selected == 1 { "[Deny]" } else { " Deny " },
            if selected == 1 && theme_enabled {
                Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
            } else if selected == 1 {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            },
        ),
    ]);

    vec![title, details, choices]
}

async fn handle_event<W>(
    event: Event,
    app: &mut App,
    command_tx: &mut W,
    engine_finished: bool,
) -> krabb_core::Result<bool>
where
    W: AsyncWrite + Unpin,
{
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            app.input_cursor_needs_visibility = true;

            if key.code == KeyCode::Esc && app.clear_selection() {
                return Ok(false);
            }

            if let Some(range) = app.pointer.selection.and_then(Selection::characters) {
                app.pointer.selection = None;

                let end = range.end.min(app.input.len());
                let range = range.start.min(end)..end;

                let replaces = match key.code {
                    KeyCode::Backspace | KeyCode::Delete => true,

                    KeyCode::Char(_) => text_key(key.modifiers),

                    _ => false,
                };

                if replaces {
                    app.input.drain(range.clone());
                    app.cursor = range.start;
                    app.history_index = None;

                    if matches!(key.code, KeyCode::Backspace | KeyCode::Delete) {
                        return Ok(false);
                    }
                }
            }

            if app.statusline_picker {
                match key.code {
                    KeyCode::Up => {
                        app.statusline_selection = app.statusline_selection.saturating_sub(1);
                    }

                    KeyCode::Down => {
                        app.statusline_selection = app
                            .statusline_selection
                            .saturating_add(1)
                            .min(STATUSLINE_ITEMS.len().saturating_sub(1));
                    }

                    KeyCode::Char(' ') => {
                        let item = STATUSLINE_ITEMS[app.statusline_selection].1;

                        if !statusline_item_enabled(app.statusline_draft, item)
                            || STATUSLINE_ITEMS
                                .iter()
                                .filter(|(_, name)| {
                                    statusline_item_enabled(app.statusline_draft, name)
                                })
                                .count()
                                > 1
                        {
                            toggle_statusline_item(&mut app.statusline_draft, item);
                        }
                    }

                    KeyCode::Enter => {
                        app.statusline = app.statusline_draft;
                        app.statusline_changed = true;
                        app.statusline_picker = false;
                        app.push_bot("Statusline updated.\n".into());
                        app.complete_local_interaction("Statusline updated.".into());
                    }

                    KeyCode::Esc => {
                        app.statusline_picker = false;
                        app.statusline_draft = app.statusline;
                        app.push_bot("Statusline unchanged.\n".into());
                        app.complete_local_interaction("Statusline unchanged.".into());
                    }

                    _ => {}
                }

                return Ok(false);
            }

            if let Some(approvals) = app.approval_prompts() {
                match key.code {
                    KeyCode::Left => {
                        app.approval_selection = 0;
                        return Ok(false);
                    }

                    KeyCode::Right => {
                        app.approval_selection = 1;
                        return Ok(false);
                    }

                    KeyCode::Up | KeyCode::Down => return Ok(false),

                    KeyCode::Enter if app.input.is_empty() => {
                        if let Some(id) = approvals.first() {
                            let command =
                                if app.approval_selection == 0 { "approve" } else { "deny" };

                            app.input = format!("/{command} {id}").chars().collect();
                            app.cursor = app.input.len();
                        }
                    }

                    KeyCode::Esc => return Ok(false),

                    _ => {}
                }
            }

            if let Some(suggestions) =
                command_suggestions(&app.input.iter().collect::<String>(), &app.command_options)
            {
                match key.code {
                    KeyCode::Up => {
                        app.command_selection = app.command_selection.saturating_sub(1);
                        return Ok(false);
                    }

                    KeyCode::Down => {
                        app.command_selection = app
                            .command_selection
                            .saturating_add(1)
                            .min(suggestions.len().saturating_sub(1));

                        return Ok(false);
                    }

                    KeyCode::Enter => {
                        let input = app.input.iter().collect::<String>();

                        let typed = suggestions
                            .get(app.command_selection)
                            .map(|(command, _)| typeable(command))
                            .filter(|typed| *typed != input);

                        if let Some(typed) = typed {
                            app.input = typed.chars().collect();
                            app.cursor = app.input.len();
                            app.input_scroll.follow_latest();
                            return Ok(false);
                        }
                    }

                    _ => {}
                }
            }

            if let Some(request) = tab_key(key) {
                app.tab_request = Some(request);
                return Ok(false);
            }

            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(event::KeyModifiers::CONTROL) => {
                    return Ok(true);
                }

                KeyCode::Char('v')
                    if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    match crate::attachments::clipboard() {
                        Ok(attachment) => app.attach(vec![attachment]),
                        Err(message) => app.status = message,
                    }
                }

                KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.input.insert(app.cursor, '\n');
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                    app.history_index = None;
                }

                KeyCode::Char(character) if text_key(key.modifiers) => {
                    app.input.insert(app.cursor, character);
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                    app.history_index = None;
                }

                KeyCode::Enter
                    if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
                {
                    app.input.insert(app.cursor, '\n');
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                    app.history_index = None;
                }

                KeyCode::Backspace if app.cursor > 0 && app.remove_label() => {}

                KeyCode::Backspace if app.cursor > 0 => {
                    app.cursor -= 1;
                    app.input.remove(app.cursor);
                    app.input_scroll.follow_latest();
                }

                KeyCode::Delete if app.cursor < app.input.len() => {
                    app.input.remove(app.cursor);
                    app.input_scroll.follow_latest();
                }

                KeyCode::Left if app.cursor > 0 => {
                    app.cursor -= 1;
                    app.input_scroll.follow_latest();
                }

                KeyCode::Right if app.cursor < app.input.len() => {
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                }

                KeyCode::Home => {
                    app.cursor = 0;
                    app.input_scroll.follow_latest();
                }

                KeyCode::End => {
                    app.cursor = app.input.len();
                    app.input_scroll.follow_latest();
                }

                KeyCode::Up if !app.input.contains(&'\n') => app.history_up(),
                KeyCode::Down if !app.input.contains(&'\n') => app.history_down(),

                KeyCode::PageUp => {
                    app.transcript_scroll.page_up();
                }

                KeyCode::PageDown => {
                    app.transcript_scroll.page_down();
                }

                KeyCode::Enter => {
                    let line = app.input.iter().collect::<String>();

                    let command = line.trim();

                    // Tabs belong to this window, not to the session, so they work while it is
                    // busy or reconnecting.
                    if let Some(request) = tabs::parse(command) {
                        match request {
                            Ok(request) => app.tab_request = Some(request),
                            Err(usage) => app.status = usage,
                        }

                        app.input.clear();
                        app.cursor = 0;
                        return Ok(false);
                    }

                    if engine_finished && !matches!(command, "/quit" | "/exit") {
                        app.status = app.reconnect.status().into();
                        return Ok(false);
                    }

                    let busy = app.generation_active
                        || app.session_working
                        || !app.pending_interactions.is_empty()
                        || !app.queue.is_empty();
                    let ordinary = !command.starts_with('/') && !command.starts_with('!');
                    let is_task_command = krabb_core::task::command(command);
                    let is_queue_command = command == "/queue"
                        || command == "/unqueue"
                        || command.starts_with("/unqueue ");
                    let is_live_control = (ordinary && !app.compaction_active)
                        || is_task_command
                        || matches!(
                            command,
                            "/approvals" | "/approve" | "/always" | "/deny" | "/quit" | "/exit"
                        )
                        || command.starts_with("/approve ")
                        || command.starts_with("/always ")
                        || command.starts_with("/deny ")
                        || is_queue_command
                        || command == "/animation"
                        || command == "/attach"
                        || command.starts_with("/attach ")
                        || command.starts_with("/animation ")
                        || command == "/statusline"
                        || command.starts_with("/statusline ");

                    if (app.generation_active
                        || app.compaction_active
                        || app.session_working
                        || !app.pending_interactions.is_empty())
                        && !is_live_control
                    {
                        app.status = if app.generation_active {
                            "A response is still running, so use /approvals, /approve, /deny, or \
                            Esc."
                                .into()
                        } else if app.compaction_active {
                            "Krabb is compacting this conversation, so wait for it to finish."
                                .into()
                        } else {
                            "Krabb is working in this session, so wait for the turn to finish."
                                .into()
                        };

                        if !app.generation_active && !app.compaction_active {
                            app.push_system(&app.status.clone());
                        }

                        return Ok(false);
                    }

                    if ordinary && !busy && !app.unsaved.is_empty() {
                        app.status = UNSAVED_FIRST.into();
                        return Ok(false);
                    }

                    let attached =
                        app.attachments.iter().any(|item| line.contains(item.label.as_str()));

                    if ordinary && busy && attached {
                        app.status = "Krabb is busy, so send the attachments after this turn \
                            finishes."
                            .into();
                        return Ok(false);
                    }

                    app.input.clear();
                    app.cursor = 0;
                    app.input_scroll.follow_latest();
                    app.history_index = None;

                    let attaching = command == "/attach" || command.starts_with("/attach ");

                    // A command, or a message queued while busy, took the draft's place, so the
                    // attachments it no longer names go with it.
                    if (!ordinary || busy) && !attaching {
                        app.attachments = app.referenced(&line);
                    }

                    let sending = ordinary && !busy && attached;

                    if line.trim().is_empty() && !sending {
                        return Ok(false);
                    }

                    let shown = line.clone();

                    let is_approval =
                        matches!(command, "/approvals" | "/approve" | "/always" | "/deny")
                            || command.starts_with("/approve ")
                            || command.starts_with("/always ")
                            || command.starts_with("/deny ");

                    if !(is_task_command
                        || is_queue_command
                        || busy && ordinary
                        || app.generation_active && is_approval
                        || matches!(line.as_str(), "/clear" | "/quit" | "/exit"))
                    {
                        app.begin_interaction(&line);
                    }

                    app.transcript_scroll.follow_latest();

                    if !(busy && ordinary) {
                        app.push_user(&shown);
                    }

                    app.remember_input(&line);

                    if line == "/history" || line.starts_with("/history ") {
                        let output = app.history_command(command);
                        app.push_bot(format!("{output}\n"));
                        app.complete_local_interaction(output);
                        return Ok(false);
                    }

                    if let Some(model) = line
                        .strip_prefix("/model set ")
                        .or_else(|| {
                            line.strip_prefix("/model ").filter(|value| {
                                !matches!(value.trim(), "help" | "list" | "show" | "set")
                            })
                        })
                        .map(str::trim)
                        && crate::valid_model(model)
                    {
                        app.pending_model = Some(model.to_owned());
                    }

                    if let Some(workspace) = line.strip_prefix("/workspace ").map(str::trim)
                        && !workspace.is_empty()
                    {
                        app.pending_workspace = crate::resolve_workspace(workspace).ok();
                    }

                    if line == "/clear" {
                        app.pending_clear = true;
                    }

                    if let Some(workspace) = line.strip_prefix("/workspace ").map(str::trim)
                        && !workspace.is_empty()
                        && let Ok(workspace) = crate::resolve_workspace(workspace)
                    {
                        app.workspace = workspace.unwrap_or_else(|| app.default_workspace.clone());
                    }

                    if line == "/statusline" {
                        app.statusline_draft = app.statusline;
                        app.statusline_selection = 0;
                        app.statusline_picker = true;
                        app.push_bot("Choose which details appear in the statusline.\n".into());
                        return Ok(false);
                    }

                    if let Some(value) = line.strip_prefix("/statusline ") {
                        let value = value.trim();

                        if value == "reset" {
                            app.statusline = StatuslineOptions::default();
                            app.statusline_changed = true;
                            app.push_bot("Statusline restored to its default.\n".into());

                            app.complete_local_interaction(
                                "Statusline restored to its default.".into(),
                            );
                        } else {
                            let error =
                                "Use /statusline to choose visible details, or /statusline reset.";
                            app.push_bot(format!("{error}\n"));
                            app.complete_local_interaction(error.into());
                        }

                        return Ok(false);
                    }

                    if let Some(path) = command
                        .strip_prefix("/attach")
                        .filter(|rest| rest.is_empty() || rest.starts_with(' '))
                    {
                        let base = std::env::var_os("KRABB_TUI_LAUNCH_DIR")
                            .map(PathBuf::from)
                            .or_else(|| std::env::current_dir().ok())
                            .unwrap_or_default();

                        // The command took the draft's place, so earlier labels come back first.
                        let labels = app.attachments.iter().map(|item| item.label.clone());

                        for label in labels.collect::<Vec<_>>() {
                            app.insert_label(&label);
                        }

                        let message = match crate::attachments::named(path, &base) {
                            Ok(attachment) => {
                                app.attach(vec![attachment]);
                                app.status.clone()
                            }

                            Err(error) => error,
                        };

                        app.push_bot(format!("{message}\n"));
                        app.complete_local_interaction(message);
                        return Ok(false);
                    }

                    if line == "/animation" {
                        let state = if app.typewriter { "on" } else { "off" };

                        app.push_bot(format!(
                            "Typewriter animation is {state}.\nUse /animation \
                                             on or /animation off.\n"
                        ));
                        app.complete_local_interaction(format!("Typewriter animation is {state}."));
                        return Ok(false);
                    }

                    if let Some(value) = line.strip_prefix("/animation ") {
                        match value.trim() {
                            "on" => app.typewriter = true,

                            "off" => {
                                app.typewriter = false;
                                app.reveal_all();
                            }

                            _ => {
                                let message = "Usage: /animation [on|off].";
                                app.push_bot(format!("{message}\n"));
                                app.complete_local_interaction(message.into());
                                return Ok(false);
                            }
                        }

                        app.statusline_changed = true;
                        let state = if app.typewriter { "enabled" } else { "disabled" };

                        let message = format!("Typewriter animation {state}.");
                        app.push_bot(format!("{message}\n"));
                        app.complete_local_interaction(message);
                        return Ok(false);
                    }

                    if line == "/quit" || line == "/exit" {
                        app.exiting = true;
                        return Ok(true);
                    }

                    if command == "/compact" {
                        app.begin_compaction();
                    }

                    let attachments =
                        if ordinary && !busy { app.referenced(&line) } else { Vec::new() };

                    let encoded = crate::attachments::encode(&line, &attachments);

                    if send_command(command_tx, &encoded).await.is_err() {
                        app.engine_unreachable = true;
                        app.status = "Reconnecting to Krabb".into();
                        return Ok(false);
                    }

                    if let Some(id) = command
                        .strip_prefix("/approve ")
                        .or(command.strip_prefix("/always "))
                        .or(command.strip_prefix("/deny "))
                    {
                        app.dismissed_approvals.insert(id.trim().to_owned());
                    }

                    if !app.generation_active {
                        app.reply_pending = true;
                        app.reply_system = line.starts_with('/') || line.starts_with('!');
                    }
                }

                KeyCode::Esc if app.input.is_empty() && key.modifiers.is_empty() => {
                    if app.escape_busy(engine_finished) {
                        app.status = "Krabb is busy, so press Ctrl+C to leave now.".into();
                        return Ok(false);
                    }

                    app.exiting = true;
                    return Ok(true);
                }

                _ => {}
            }
        }

        Event::Mouse(mouse) => {
            app.mouse_position = Some((mouse.column, mouse.row));

            if let Some(command) = app.point(mouse, Instant::now()) {
                return run_action(&command, app, command_tx, engine_finished).await;
            }

            match mouse.kind {
                MouseEventKind::Moved | MouseEventKind::Drag(_) => {}

                MouseEventKind::ScrollUp => {
                    if app
                        .input_area
                        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
                    {
                        app.input_scroll.scroll_up(1);
                    } else {
                        app.transcript_scroll.scroll_up(3);
                    }
                }

                MouseEventKind::ScrollDown => {
                    if app
                        .input_area
                        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
                    {
                        app.input_scroll.scroll_down(1);
                    } else {
                        app.transcript_scroll.scroll_down(3);
                    }
                }

                _ => {}
            }
        }

        Event::Paste(text) => {
            app.input_cursor_needs_visibility = true;
            app.pointer.selection = None;

            if let Some(attachments) = crate::attachments::pasted(&text) {
                app.attach(attachments);
            } else if app.statusline_picker {
                app.status = "Close the status line picker before pasting.".into();
            } else {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");

                for character in text.chars() {
                    app.input.insert(app.cursor, character);
                    app.cursor += 1;
                }

                app.input_scroll.follow_latest();
                app.history_index = None;
            }
        }

        _ => {}
    }

    Ok(false)
}

/// The tab a key asks for: Ctrl+T opens one, Ctrl+W closes it, Ctrl+PageUp and Ctrl+PageDown
/// move between them, and Alt+0 to Alt+9 jump to one.
fn tab_key(key: event::KeyEvent) -> Option<tabs::Request> {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);

    match key.code {
        KeyCode::Char('t') if control => Some(tabs::Request::New(None)),
        KeyCode::Char('w') if control => Some(tabs::Request::Close(None)),
        KeyCode::PageUp if control => Some(tabs::Request::Previous),
        KeyCode::PageDown if control => Some(tabs::Request::Next),

        KeyCode::Char(digit) if key.modifiers.contains(KeyModifiers::ALT) => {
            digit.to_digit(10).map(|number| tabs::Request::Go(number as usize))
        }

        _ => None,
    }
}

/// Runs a clicked COMMAND exactly as if it were typed and sent, keeping the draft around it.
async fn run_action<W>(
    command: &str,
    app: &mut App,
    command_tx: &mut W,
    engine_finished: bool,
) -> krabb_core::Result<bool>
where
    W: AsyncWrite + Unpin,
{
    if app.statusline_picker {
        return Ok(false);
    }

    let input = std::mem::replace(&mut app.input, command.chars().collect());
    let cursor = std::mem::replace(&mut app.cursor, app.input.len());

    // The action runs as a command but leaves the draft, and its attachments, as they were.
    let attachments = std::mem::take(&mut app.attachments);
    let enter = Event::Key(event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let quit = Box::pin(handle_event(enter, app, command_tx, engine_finished)).await;

    app.input = input;
    app.cursor = cursor.min(app.input.len());
    app.attachments = attachments;

    quit
}

/// Reads the rest of a burst of waiting events, allowing short gaps between pasted chunks.
fn burst(events: &mut Vec<Event>) {
    let mut wait = Duration::ZERO;

    while events.len() < PASTE_EVENTS && event::poll(wait).unwrap_or(false) {
        let Ok(event) = event::read() else { break };

        events.push(event);
        wait = PASTE_GAP;
    }
}

/// Joins runs of text keys that arrived together into one paste; typed keys arrive one by one.
fn coalesce(events: Vec<Event>) -> Vec<Event> {
    let mut output = Vec::with_capacity(events.len());
    let mut run: Vec<Event> = Vec::new();
    let mut text = String::new();

    let flush = |run: &mut Vec<Event>, text: &mut String, output: &mut Vec<Event>| {
        if text.chars().count() >= 2 {
            output.push(Event::Paste(std::mem::take(text)));
            run.clear();
        } else {
            output.append(run);
            text.clear();
        }
    };

    for event in events {
        let character = match &event {
            Event::Key(key) if key.kind != KeyEventKind::Press => {
                run.push(event);
                continue;
            }

            Event::Key(key) if text_key(key.modifiers) => match key.code {
                KeyCode::Char(character) => Some(character),
                KeyCode::Enter => Some('\n'),
                KeyCode::Tab => Some('\t'),
                _ => None,
            },

            _ => None,
        };

        match character {
            Some(character) => {
                text.push(character);
                run.push(event);
            }

            None => {
                flush(&mut run, &mut text, &mut output);
                output.push(event);
            }
        }
    }

    flush(&mut run, &mut text, &mut output);
    output
}

/// Plain or shifted keys, or AltGr, which Windows reports as Control and Alt held together.
fn text_key(modifiers: KeyModifiers) -> bool {
    let rest = modifiers.difference(KeyModifiers::SHIFT);

    rest.is_empty() || rest == KeyModifiers::CONTROL | KeyModifiers::ALT
}

/// Deletes a clipboard image Krabb saved once it is no longer attached.
fn forget(attachment: &crate::attachments::Attachment) {
    if attachment.temporary {
        let _ = std::fs::remove_file(&attachment.path);
    }
}

fn draw(frame: &mut ratatui::Frame<'_>, app: &mut App) {
    let input_text = app.input.iter().collect::<String>();
    let input_width = frame.area().width;
    let input_view = input_view(&app.input, app.cursor, input_width);

    let input_content_rows = input_view.rows.len();
    let input_rows = input_content_rows.clamp(1, INPUT_MAX_ROWS);
    app.input_scroll.set_extent(input_content_rows, input_rows);

    let approvals = app.approval_prompts().unwrap_or_default();
    let suggestions = command_suggestions(&input_text, &app.command_options);
    let popup_rows = if app.statusline_picker {
        STATUSLINE_ITEMS.len().min(u16::MAX as usize) as u16
    } else if !approvals.is_empty() {
        3
    } else if let Some(items) = suggestions.as_ref() {
        items.len().min(7) as u16
    } else {
        queue_rows(&app.queue).len() as u16
    };

    let is_working = app.generation_active
        || app.compaction_active
        || app.session_working
        || app.running_command.is_some();

    // The working indicator sits right above the composer, so it needs no gap of its own.
    let composer_gap = if is_working { 0 } else { COMPOSER_GAP_ROWS };

    let picker_gap = if popup_rows > 0 { COMPOSER_GAP_ROWS } else { 0 };

    if app.input_cursor_needs_visibility {
        app.input_scroll.ensure_visible(usize::from(input_view.cursor.1));
        app.input_cursor_needs_visibility = false;
    }

    let input_scroll = app.input_scroll.offset.min(u16::MAX as usize) as u16;

    // The bar appears once a second tab opens, so a single session looks as it always has.
    let (bar_area, main_area) = if app.tab_labels.len() > 1 {
        // A short window keeps its rows for the conversation rather than the gap under the bar.
        let gap = u16::from(frame.area().height >= BAR_GAP_HEIGHT);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(gap), Constraint::Min(1)])
            .split(frame.area());

        (Some(rows[0]), rows[2])
    } else {
        (None, frame.area())
    };

    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(composer_gap),
            Constraint::Length(popup_rows),
            Constraint::Length(picker_gap),
            Constraint::Length(input_rows as u16 + 2),
            Constraint::Length(1),
        ])
        .split(main_area);

    let transcript_width = areas[0].width;
    let content_height = areas[0].height;
    let indicator_height = if is_working { content_height.min(2) } else { 0 };

    let transcript_height = content_height.saturating_sub(indicator_height) as usize;

    app.refresh_transcript_layout(transcript_width);

    let statusline_text = render_statusline(app);
    let footer_style =
        if app.theme_enabled { Style::default().fg(Color::DarkGray) } else { Style::default() };

    let transcript_area =
        Rect::new(areas[0].x, areas[0].y, areas[0].width, transcript_height as u16);

    app.transcript_area = Some(transcript_area);

    let border_style =
        if app.theme_enabled { Style::default().fg(Color::DarkGray) } else { Style::default() };

    let popup = if !approvals.is_empty() {
        Popup::Approval
    } else if suggestions.is_some() {
        Popup::Commands
    } else {
        Popup::None
    };

    let title = composer_title(app, popup, border_style);

    let layout = app.transcript_layout.as_mut().expect("layout was refreshed");

    let hovered_message = if app.pointer.selecting() {
        None
    } else {
        hovered_message_at(
            app.mouse_position,
            transcript_area,
            app.transcript_scroll.offset,
            layout.messages.iter().map(|message| &message.rows),
        )
    };

    if layout.hovered_message != hovered_message {
        layout.hovered_rows = hovered_message.map(|index| {
            let mut rows = wrap_message(
                &app.transcript,
                &app.name,
                transcript_width,
                &layout.messages[index],
                true,
            );

            if !app.theme_enabled {
                strip_transcript_colors(&mut rows.lines);
            }

            rows
        });

        layout.hovered_message = hovered_message;
    }

    let (before, hovered, after) = match (layout.hovered_message, &layout.hovered_rows) {
        (Some(index), Some(hovered)) => {
            let range = layout.messages[index].rows.clone();

            (..range.start, Some(hovered), range.end..)
        }

        _ => (..layout.rows.len(), None, layout.rows.len()..),
    };

    let after_start = after.start;
    let hovered_lines = hovered.map_or(&[][..], |rows| rows.lines.as_slice());
    let hovered_marks = hovered.map_or(&[][..], |rows| rows.marks.as_slice());
    let total_rows = before.end + hovered_lines.len() + layout.rows[after.clone()].len();

    app.transcript_scroll.set_extent(total_rows, transcript_height);

    let start = app.transcript_scroll.offset;

    let visible_rows = layout.rows[before]
        .iter()
        .chain(hovered_lines)
        .chain(&layout.rows[after.clone()])
        .skip(start)
        .take(transcript_height)
        .collect::<Vec<_>>();

    let visible_marks = layout.marks[before]
        .iter()
        .chain(hovered_marks)
        .chain(&layout.marks[after])
        .skip(start)
        .take(transcript_height)
        .copied()
        .collect::<Vec<_>>();

    let mut hits = pointer::transcript_hits(&visible_rows, &visible_marks, transcript_area);

    hits.retain(|hit| action_live(&approvals, &hit.command));

    let transcript = TranscriptViewport { rows: &visible_rows };

    let (cursor_x, cursor_y) = input_view.cursor;
    let input_starts = input_view.starts;
    let input_lines = input_view
        .rows
        .into_iter()
        .map(|row| match row.strip_prefix(PROMPT).filter(|_| app.theme_enabled) {
            Some(rest) => Line::from(vec![
                Span::styled(PROMPT, Style::default().fg(ACCENT_COLOR)),
                Span::raw(rest.to_owned()),
            ]),

            None => Line::from(row),
        })
        .collect::<Vec<_>>();

    let input = Paragraph::new(input_lines).scroll((input_scroll, 0)).block(
        Block::default()
            .border_type(BorderType::Plain)
            .borders(Borders::TOP | Borders::BOTTOM)
            .border_style(border_style)
            .title(title),
    );

    let footer_text = format!(" | {} | /help for commands", app.name);

    let footer_width = UnicodeWidthStr::width(footer_text.as_str()).min(u16::MAX as usize) as u16;

    let footer_areas = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(footer_width)])
        .split(areas[5]);

    let statusline_elapsed =
        app.statusline_started.map_or(Duration::ZERO, |started| started.elapsed());

    let statusline_offset =
        (statusline_elapsed.as_millis() / STATUSLINE_SCROLL_INTERVAL.as_millis()) as usize;

    let statusline = Paragraph::new(marquee_statusline(
        &statusline_text,
        footer_areas[0].width as usize,
        statusline_offset,
    ))
    .style(footer_style);

    let footer_line = if app.theme_enabled {
        Line::from(vec![
            Span::raw(" | "),
            Span::styled(app.name.clone(), Style::default().fg(ACCENT_COLOR)),
            Span::raw(" | /help for commands"),
        ])
    } else {
        Line::raw(footer_text)
    };

    let footer = Paragraph::new(footer_line).alignment(Alignment::Right).style(footer_style);

    frame.render_widget(
        transcript,
        Rect::new(areas[0].x, areas[0].y, areas[0].width, transcript_height as u16),
    );

    if app.hyperlinks {
        let shown = before.end..before.end + hovered_lines.len();

        let links = layout
            .links
            .iter()
            .filter_map(|link| {
                let row = if link.row < before.end {
                    link.row
                } else if link.row >= after_start {
                    link.row - after_start + shown.end
                } else {
                    return None;
                };

                Some((row, link))
            })
            .chain(
                hovered
                    .into_iter()
                    .flat_map(|rows| &rows.links)
                    .map(|link| (link.row + shown.start, link)),
            );

        for (row, link) in links {
            if let Some(y) = row.checked_sub(start).filter(|y| *y < transcript_height) {
                rich::hyperlink(frame.buffer_mut(), transcript_area, y as u16, link);
            }
        }
    }

    if let Some((first, last)) = app.pointer.selection.and_then(Selection::cells) {
        selection::highlight(
            frame.buffer_mut(),
            transcript_area,
            start,
            &layout.marks,
            first,
            last,
        );
    }

    if is_working && content_height > 0 {
        let started = if app.compaction_active {
            app.compaction_started
        } else if app.generation_active {
            app.generation_started
        } else {
            app.running_command.as_ref().map(|(_, started)| *started)
        };

        let elapsed_label =
            started.map_or_else(|| "0s".into(), |started| format_elapsed(started.elapsed()));

        let text = if app.compaction_active {
            format!("{}  |  {elapsed_label}", app.compaction_message)
        } else if app.generation_active {
            // The composer's key line already offers Esc, so only a requested stop is named.
            let message =
                if app.interrupt_requested { "Stopping…" } else { app.generation_message };

            format!("{message}  |  {elapsed_label}")
        } else if let Some((name, _)) = &app.running_command {
            format!("Krabb is running {name}  |  {elapsed_label}")
        } else {
            "Krabb is working in this session  |  waiting for the turn to finish".into()
        };

        let elapsed = started.map_or_else(
            || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
            },
            |started| started.elapsed(),
        );

        let line = generation_status_line(&text, elapsed);

        let indicator_area = Rect::new(
            areas[0].x,
            areas[0].y.saturating_add(areas[0].height.saturating_sub(1)),
            areas[0].width,
            1,
        );

        frame.render_widget(Paragraph::new(line), indicator_area);
    }

    if popup_rows > 0 {
        let popup_area = areas[2];

        if app.statusline_picker {
            let selected = app.statusline_selection.min(STATUSLINE_ITEMS.len().saturating_sub(1));
            app.statusline_selection = selected;

            let items = STATUSLINE_ITEMS
                .iter()
                .enumerate()
                .map(|(index, (label, item))| {
                    let style = if index == selected && app.theme_enabled {
                        Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
                    } else if index == selected {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };

                    let rail_style = if app.theme_enabled {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default()
                    };

                    let checked = if statusline_item_enabled(app.statusline_draft, item) {
                        "[x]"
                    } else {
                        "[ ]"
                    };

                    ListItem::new(Line::from(vec![
                        Span::styled("▌ ", rail_style),
                        Span::styled(format!("{checked} {label}"), style),
                    ]))
                })
                .collect::<Vec<_>>();

            frame.render_widget(List::new(items), popup_area);
        } else if !approvals.is_empty() {
            let summary = app.issued.get(&approvals[0]).cloned();
            let rows =
                approval_picker(&approvals[0], summary, app.approval_selection, app.theme_enabled);

            let rail_style = if app.theme_enabled {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default()
            };

            let rows = rows
                .into_iter()
                .map(|mut row| {
                    row.spans.insert(0, Span::styled("▌ ", rail_style));

                    row
                })
                .collect::<Vec<_>>();

            if let Some(choices) = rows.get(2).filter(|_| popup_area.height > 2) {
                let id = &approvals[0];

                let labels =
                    [("Approve", format!("/approve {id}")), ("Deny", format!("/deny {id}"))];

                hits.extend(pointer::label_hits(
                    choices,
                    popup_area.x,
                    popup_area.y.saturating_add(2),
                    &labels,
                ));
            }

            let popup = Paragraph::new(rows);

            frame.render_widget(popup, popup_area);
        } else if let Some(suggestions) = suggestions {
            let selected = app.command_selection.min(suggestions.len().saturating_sub(1));
            app.command_selection = selected;
            let first = selected.saturating_sub(6);

            let command_width = app
                .command_options
                .iter()
                .map(|(command, _)| UnicodeWidthStr::width(*command))
                .max()
                .unwrap_or(26)
                .max(26);

            let items = suggestions
                .iter()
                .enumerate()
                .skip(first)
                .take(7)
                .map(|(index, (command, description))| {
                    let style = if index == selected && app.theme_enabled {
                        Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
                    } else if index == selected {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };

                    let rail_style = if app.theme_enabled {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default()
                    };

                    ListItem::new(Line::from(vec![
                        Span::styled("▌ ", rail_style),
                        Span::styled(format!("{command:<command_width$}  "), style),
                        Span::styled(
                            *description,
                            if app.theme_enabled {
                                Style::default().fg(Color::DarkGray)
                            } else {
                                Style::default()
                            },
                        ),
                    ]))
                })
                .collect::<Vec<_>>();

            let popup = List::new(items);

            frame.render_widget(popup, popup_area);
        } else {
            let style = if app.theme_enabled {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default()
            };

            let rows = queue_rows(&app.queue)
                .into_iter()
                .map(|row| Line::from(vec![Span::styled("▌ ", style), Span::styled(row, style)]))
                .collect::<Vec<_>>();

            frame.render_widget(Paragraph::new(rows), popup_area);
        }
    }

    frame.render_widget(input, areas[4]);
    frame.render_widget(statusline, footer_areas[0]);
    frame.render_widget(footer, footer_areas[1]);

    if !app.theme_enabled {
        for cell in &mut frame.buffer_mut().content {
            cell.fg = Color::Reset;
            cell.bg = Color::Reset;
            cell.underline_color = Color::Reset;
        }
    }

    let input_area = areas[4];
    app.input_area = Some(input_area);

    if let Some(range) = app.pointer.selection.and_then(Selection::characters) {
        pointer::highlight_input(
            frame.buffer_mut(),
            input_area,
            &app.input,
            &input_starts,
            usize::from(input_scroll),
            range,
        );
    }

    if let Some(area) = bar_area {
        let (line, targets) = tabs::bar(&app.tab_labels, app.current_tab, area, app.theme_enabled);

        frame.render_widget(Paragraph::new(line), area);

        hits.extend(targets.into_iter().map(|(area, command)| pointer::Hit { area, command }));
    }

    app.pointer.hits = hits;
    app.pointer.hovered =
        if app.pointer.dragging() { None } else { app.pointer.hit(app.mouse_position) };

    if let Some(hit) = app.pointer.hovered.map(|index| &app.pointer.hits[index]) {
        pointer::emphasize(frame.buffer_mut(), hit);
    }

    draw_notice(frame, app, input_area);

    if !is_working {
        let cursor_position = (
            input_area.x.saturating_add(cursor_x),
            input_area.y.saturating_add(1).saturating_add(
                cursor_y.saturating_sub(input_scroll).min(input_rows.saturating_sub(1) as u16),
            ),
        );

        if input_area.contains(cursor_position.into()) {
            frame.set_cursor_position(cursor_position);
        }
    }
}

/// Shows the first queued messages with their positions, and how many more wait after them.
fn queue_rows(queue: &[crate::queue::Queued]) -> Vec<String> {
    let shown = if queue.len() > QUEUE_ROWS { QUEUE_ROWS - 1 } else { queue.len() };

    let mut rows = queue
        .iter()
        .take(shown)
        .enumerate()
        .map(|(index, item)| format!("Queued {} · {}", index + 1, crate::queue::line(&item.text)))
        .collect::<Vec<_>>();

    if queue.len() > shown {
        rows.push(format!("{} more queued · /queue lists them", queue.len() - shown));
    }

    rows
}

/// Shows the last copy notice at the top right of the input area until it goes.
fn draw_notice(frame: &mut ratatui::Frame<'_>, app: &mut App, area: Rect) {
    let Some(notice) = &app.pointer.notice else {
        return;
    };

    let Some(shade) = notice.shade(Instant::now()) else {
        app.pointer.notice = None;
        return;
    };

    let style = match (shade, notice.failed) {
        (copy::Shade::Faint, _) => Style::default().fg(Color::DarkGray),
        (copy::Shade::Bright, true) => Style::default().add_modifier(Modifier::BOLD),

        (copy::Shade::Bright, false) => {
            Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
        }
    };

    let text =
        if notice.failed { format!(" {} ", notice.text) } else { format!(" ✓ {} ", notice.text) };

    let area = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height.min(1));

    frame.render_widget(Paragraph::new(text).style(style).alignment(Alignment::Right), area);
}

/// Whether VALUE is exactly the command its LABEL promises: `Approve` only `/approve <id>` and
/// `Deny` only `/deny <id>`, so text that mimics an action cannot click another one.
fn labelled(label: &str, value: &str) -> bool {
    let verb = match label {
        "Approve" => "/approve ",
        "Deny" => "/deny ",
        _ => return false,
    };

    value
        .strip_prefix(verb)
        .is_some_and(|id| id.len() == 24 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Whether a clicked COMMAND can still run, given the APPROVALS that wait for an answer.
fn action_live(approvals: &[String], command: &str) -> bool {
    match command.split_once(' ') {
        Some(("/approve" | "/deny", id)) => approvals.iter().any(|pending| pending == id.trim()),
        _ => false,
    }
}

/// The composer's title: its first hint names what Enter does now, so it takes the accent when
/// THEMED, and the other hints stay quiet.
const SEND: (&str, &str) = ("Enter", "Send");

const NEW_LINE: (&str, &str) = ("Ctrl+O", "New Line");

/// Windows terminals keep Ctrl+V for their own text paste, so it never reaches Krabb there;
/// both keys attach an image everywhere, and the hint names the one that works.
#[cfg(windows)]
const IMAGE: (&str, &str) = ("Alt+V", "Image");

#[cfg(not(windows))]
const IMAGE: (&str, &str) = ("Ctrl+V", "Image");

/// The list shown above the composer that takes the keys instead of the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Popup {
    None,
    Approval,
    Commands,
}

/// The composer's mode, named in its top rule, and the keys that act in it.
fn composer_state(app: &App, popup: Popup) -> (String, Vec<(&'static str, &'static str)>) {
    if app.exiting {
        return ("Exiting Krabb…".into(), Vec::new());
    }

    if app.statusline_picker {
        let keys = vec![("↑/↓", "Move"), ("Space", "Toggle"), ("Enter", "Save"), ("Esc", "Cancel")];

        return ("Statusline".into(), keys);
    }

    if app.compaction_active {
        return ("Compacting Conversation…".into(), Vec::new());
    }

    // An open approval ignores Esc, so it offers only the keys that answer it.
    if popup == Popup::Approval {
        return ("Approval".into(), vec![("←/→", "Choose"), ("Enter", "Select")]);
    }

    let stop = if app.generation_active {
        ("Esc", "Interrupt")
    } else if app.session_working {
        ("Ctrl+C", "Quit")
    } else {
        ("Esc", "Quit")
    };

    if popup == Popup::Commands {
        return ("Command".into(), vec![("↑/↓", "Move"), ("Enter", "Choose"), stop]);
    }

    ("Message".into(), vec![SEND, NEW_LINE, IMAGE, stop])
}

/// The composer's top rule: a short rule, the mode, then each key in bold before its action, so
/// the keys read as keys to press.
fn composer_title(app: &App, popup: Popup, rule: Style) -> Line<'static> {
    let (label, keys) = composer_state(app, popup);
    let themed = app.theme_enabled;

    let style = |style: Style| if themed { style } else { Style::default() };

    let label_style = Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD);

    // The terminal's own foreground, since the rule's dim color would otherwise carry over.
    let key_style = Style::default().fg(Color::Reset).add_modifier(Modifier::BOLD);
    let action_style = Style::default().fg(Color::Gray);

    let mut spans = vec![Span::styled("─ ", rule), Span::styled(label, style(label_style))];

    for (index, (key, action)) in keys.into_iter().enumerate() {
        let separator = if index == 0 { "  " } else { " · " };

        spans.push(Span::styled(separator, style(action_style)));
        spans.push(Span::styled(key, style(key_style)));
        spans.push(Span::styled(format!(" {action}"), style(action_style)));
    }

    spans.push(Span::raw(" "));

    Line::from(spans)
}

fn generation_status_line(text: &str, elapsed: Duration) -> Line<'static> {
    let (message, suffix) = text.split_once("  |  ").unwrap_or((text, ""));
    let base_style = Style::default().fg(ACCENT_COLOR);
    let chars = message.chars().collect::<Vec<_>>();
    let phase = (elapsed.as_millis() / 40) as usize;
    let glow_center = phase as isize % (chars.len() + 32) as isize - 16;

    let mut spans = chars
        .into_iter()
        .enumerate()
        .map(|(index, character)| {
            let distance = (index as isize - glow_center).unsigned_abs();

            // The glow brightens Coral toward (255, 150, 90) so it never turns yellow.
            let strength = 16usize.saturating_sub(distance);
            let green = 111 + (39 * strength / 16) as u8;
            let blue = 44 + (46 * strength / 16) as u8;

            let color = Color::Rgb(255, green, blue);
            let style = if distance <= 16 { Style::default().fg(color) } else { base_style };

            Span::styled(character.to_string(), style)
        })
        .collect::<Vec<_>>();

    if !suffix.is_empty() {
        spans.push(Span::styled(format!(" · {suffix}"), Style::default().fg(Color::Gray)));
    }

    Line::from(spans)
}

const PROMPT: &str = "▌ ";

const PROMPT_WIDTH: u16 = 2;

/// The input as drawn: rows that wrap by character and the cursor's column and row in them.
#[derive(Debug, Eq, PartialEq)]
struct InputView {
    rows: Vec<String>,
    cursor: (u16, u16),
    starts: Vec<usize>,
}

/// Lays INPUT out in WIDTH columns, each row behind the prompt bar so the bar spans the input.
fn input_view(input: &[char], cursor: usize, width: u16) -> InputView {
    let width = usize::from(width.saturating_sub(PROMPT_WIDTH).max(1));

    let mut rows = vec![String::new()];
    let mut starts = vec![0];
    let mut column = 0_usize;
    let mut position = None;

    for index in 0..=input.len() {
        let character = input.get(index).copied();

        let character_width = match character {
            Some('\n') | None => 0,
            Some(character) => UnicodeWidthChar::width(character).unwrap_or(0),
        };

        let overflows = column + character_width > width;

        let cursor_at_full_row =
            index == cursor && matches!(character, Some('\n') | None) && column >= width;

        if column > 0 && (overflows || cursor_at_full_row) {
            rows.push(String::new());
            starts.push(index);
            column = 0;
        }

        if index == cursor {
            position = Some((column, rows.len() - 1));
        }

        match character {
            Some('\n') => {
                rows.push(String::new());
                starts.push(index + 1);
                column = 0;
            }

            Some(character) => {
                rows.last_mut().expect("rows start with one row").push(character);
                column += character_width;
            }

            None => {}
        }
    }

    let (column, row) = position.unwrap_or((column, rows.len() - 1));

    let rows = rows.into_iter().map(|row| format!("{PROMPT}{row}")).collect();

    let column = column.saturating_add(usize::from(PROMPT_WIDTH));

    InputView {
        rows,
        cursor: (column.min(u16::MAX as usize) as u16, row.min(u16::MAX as usize) as u16),
        starts,
    }
}

/// The position in INPUT, laid out around CURSOR in WIDTH columns as `input_view` does, that a
/// click at COLUMN after the prompt on ROW reaches: the character there, or the end of the row.
fn input_index(input: &[char], cursor: usize, width: u16, column: u16, row: usize) -> usize {
    let starts = input_view(input, cursor, width).starts;

    let row = row.min(starts.len() - 1);
    let end = starts.get(row + 1).copied().unwrap_or(input.len());
    let mut reached = 0;

    for (index, &character) in input.iter().enumerate().take(end).skip(starts[row]) {
        if character == '\n' {
            return index;
        }

        reached += UnicodeWidthChar::width(character).unwrap_or(0);

        if reached > usize::from(column) {
            return index;
        }
    }

    end
}

fn render_statusline(app: &App) -> String {
    let options = app.statusline;

    let mut values = Vec::new();

    if options.title {
        values.push(app.name.clone());
    }

    if options.model {
        values.push(format!("model: {}", app.model));
    }

    if options.context {
        values.push(format_context_usage(app.context_usage));
    }

    if options.session {
        values.push(format!("session: {}", session_display_name(&app.session)));
    }

    if options.workspace {
        values.push(workspace_label(&app.workspace));
    }

    if options.status {
        values.push(format!("status: {}", app.status));
    }

    values.join(" | ")
}

fn marquee_statusline(text: &str, width: usize, offset: usize) -> String {
    if width == 0 || text.is_empty() {
        return String::new();
    }

    if UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }

    let mut cycle = text.to_owned();

    cycle.push_str("   ");

    let graphemes = cycle.graphemes(true).collect::<Vec<_>>();
    let mut result = String::new();
    let mut columns = 0;

    for index in 0..graphemes.len() {
        let grapheme = graphemes[(offset + index) % graphemes.len()];
        let grapheme_width = UnicodeWidthStr::width(grapheme);

        if columns + grapheme_width > width {
            break;
        }

        result.push_str(grapheme);
        columns += grapheme_width;
    }

    result
}

fn format_context_usage(usage: Option<krabb_core::types::ContextUsage>) -> String {
    let Some(usage) = usage.filter(|usage| usage.limit > 0) else {
        return "context: unavailable".into();
    };

    let tenths_percent = (u128::from(usage.used) * 1000 / u128::from(usage.limit)) as u64;
    let used = grouped_count(usage.used);
    let limit = grouped_count(usage.limit);

    format!("context: {used}/{limit} ({}.{:01}%)", tenths_percent / 10, tenths_percent % 10)
}

fn grouped_count(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);

    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(',');
        }

        grouped.push(digit);
    }

    grouped.chars().rev().collect()
}

fn workspace_label(path: &str) -> String {
    if path.is_empty() {
        return "workspace: unset".into();
    }

    let workspace_path = PathBuf::from(path);

    let name = workspace_path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path);

    format!("workspace: {name}")
}

fn save_preferences(
    path: &std::path::Path,
    statusline: StatuslineOptions,
    typewriter: bool,
) -> krabb_core::Result<()> {
    let preferences = TuiPreferences { statusline, typewriter };

    let content = toml::to_string(&preferences)
        .map_err(|error| krabb_core::Error::Denied(error.to_string()))?;

    krabb_file::save(path, content).map_err(krabb_core::Error::from)
}

#[cfg(test)]
fn wrap_transcript(transcript: &str, name: &str, width: u16) -> Vec<Line<'static>> {
    wrap_transcript_layout(transcript, name, width).0.lines
}

#[cfg(test)]
fn wrap_transcript_layout(transcript: &str, name: &str, width: u16) -> (Rows, Vec<MessageLayout>) {
    let layout = layout_transcript(transcript, name, width, None, false);
    let rows = Rows { lines: layout.rows, marks: layout.marks, links: layout.links };

    (rows, layout.messages)
}

/// Rows of an earlier layout that a new one can move instead of wrapping again, found by
/// the hash of the text each block of rows shows.
struct Reuse {
    rows: Vec<Line<'static>>,
    marks: Vec<Mark>,
    links: Vec<Link>,
    blocks: HashMap<u64, Vec<Range<usize>>>,
}

impl Reuse {
    fn new(layout: TranscriptLayout) -> Self {
        let mut blocks = HashMap::<u64, Vec<Range<usize>>>::new();

        for (hash, rows) in layout.blocks.into_iter().rev() {
            blocks.entry(hash).or_default().push(rows);
        }

        Self { rows: layout.rows, marks: layout.marks, links: layout.links, blocks }
    }

    /// Moves the rows that showed the text hashed as HASH, if an earlier layout had them.
    fn take(&mut self, hash: u64) -> Option<Rows> {
        let range = self.blocks.get_mut(&hash)?.pop()?;
        let first = self.links.partition_point(|link| link.row < range.start);
        let last = self.links.partition_point(|link| link.row < range.end);

        let links = self.links[first..last]
            .iter()
            .map(|link| Link { row: link.row - range.start, ..link.clone() })
            .collect();

        Some(Rows {
            lines: self.rows[range.clone()].iter_mut().map(std::mem::take).collect(),
            marks: self.marks[range].to_vec(),
            links,
        })
    }
}

fn hash_of(parts: &[&str], flags: (bool, bool)) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();

    parts.hash(&mut hasher);
    flags.hash(&mut hasher);
    hasher.finish()
}

/// Wraps TRANSCRIPT for WIDTH columns. Each message whose text PREVIOUS already wrapped at
/// the same width keeps its rows, so a streamed reply re-wraps only itself. STRIP removes
/// colors from the rows it wraps.
fn layout_transcript(
    transcript: &str,
    name: &str,
    width: u16,
    previous: Option<TranscriptLayout>,
    strip: bool,
) -> TranscriptLayout {
    let mut reuse = previous.filter(|layout| layout.width == width).map(Reuse::new);
    let mut rows = Rows::default();
    let mut blocks = Vec::new();
    let mut messages = Vec::new();
    let mut wrapped = 0;

    let mut place = |rows: &mut Rows, hash: u64, wrap: &dyn Fn() -> Rows| {
        let start = rows.len();

        let block = reuse.as_mut().and_then(|reuse| reuse.take(hash)).unwrap_or_else(|| {
            let mut block = wrap();

            wrapped += 1;

            if strip {
                strip_transcript_colors(&mut block.lines);
            }

            block
        });

        rows.append(block);
        blocks.push((hash, start..rows.len()));
    };

    if width > 0 && transcript.is_empty() {
        rows.hidden(Line::styled(
            "No messages in this session yet.",
            Style::default().fg(Color::DarkGray),
        ));
    }

    let lines = if width == 0 { Vec::new() } else { transcript.lines().collect::<Vec<_>>() };

    let columns = usize::from(width);
    let offset = |line: &str| line.as_ptr() as usize - transcript.as_ptr() as usize;
    let mut index = 0;

    while index < lines.len() {
        let line = lines[index];

        if let Some((title, is_user, is_system)) = message_title(line, name) {
            index += 1;

            let body_start = index;
            let mut open_fence = None;

            while index < lines.len() {
                if let Some((character, length)) = open_fence {
                    if is_closing_code_fence(lines[index], character, length) {
                        open_fence = None;
                    } else if is_timestamped_message_title(lines[index], name) {
                        break;
                    }

                    index += 1;
                    continue;
                }

                if let Some((character, length, _)) = opening_code_fence(lines[index]) {
                    open_fence = Some((character, length));
                    index += 1;
                    continue;
                }

                if message_title(lines[index], name).is_some() {
                    break;
                }

                index += 1;
            }

            let mut body_end = index;

            while body_end > body_start && lines[body_end - 1].is_empty() {
                body_end -= 1;
            }

            let title_range = offset(line)..offset(line) + line.len();

            let body = if body_end > body_start {
                let last = lines[body_end - 1];

                offset(lines[body_start])..offset(last) + last.len()
            } else {
                title_range.end..title_range.end
            };

            let start = rows.len();
            let hash = hash_of(&[title, &transcript[body.clone()]], (is_user, is_system));
            let body_lines = &lines[body_start..body_end];

            place(&mut rows, hash, &|| {
                wrap_rail_message(title, body_lines, name, columns, is_user, is_system, false)
            });

            messages.push(MessageLayout {
                rows: start..rows.len(),
                title: title_range,
                body,
                is_user,
                is_system,
            });

            if index < lines.len() {
                rows.text(Line::raw(""), Joint::Break);

                while index < lines.len() && lines[index].is_empty() {
                    index += 1;
                }
            }

            continue;
        }

        place(&mut rows, hash_of(&[line], (false, false)), &|| {
            wrap_transcript_line(line, name, columns)
        });

        index += 1;
    }

    TranscriptLayout {
        generation: 0,
        width,
        rows: rows.lines,
        marks: rows.marks,
        links: rows.links,
        messages,
        blocks,
        wrapped,
        hovered_message: None,
        hovered_rows: None,
    }
}

/// Wraps one message from the transcript on its own, as `wrap_transcript_layout` would.
fn wrap_message(
    transcript: &str,
    name: &str,
    width: u16,
    message: &MessageLayout,
    show_timestamp: bool,
) -> Rows {
    let body = transcript[message.body.clone()].lines().collect::<Vec<_>>();

    wrap_rail_message(
        &transcript[message.title.clone()],
        &body,
        name,
        usize::from(width),
        message.is_user,
        message.is_system,
        show_timestamp,
    )
}

fn hovered_message_at<'a>(
    position: Option<(u16, u16)>,
    area: Rect,
    scroll_offset: usize,
    message_rows: impl IntoIterator<Item = &'a Range<usize>>,
) -> Option<usize> {
    let (column, row) = position?;

    if !area.contains((column, row).into()) {
        return None;
    }

    let transcript_row = scroll_offset.saturating_add(usize::from(row.saturating_sub(area.y)));

    message_rows.into_iter().position(|rows| rows.contains(&transcript_row))
}

fn strip_transcript_colors(rows: &mut [Line<'static>]) {
    for row in rows {
        for span in &mut row.spans {
            span.style = Style { fg: None, bg: None, underline_color: None, ..span.style };
        }
    }
}

fn message_title<'a>(line: &'a str, name: &str) -> Option<(&'a str, bool, bool)> {
    if line == "You" || line.starts_with("You | ") {
        Some((line, true, false))
    } else if line == "System" || line.starts_with("System | ") {
        Some((line, false, true))
    } else if line == name || line.starts_with(&format!("{name} | ")) {
        Some((line, false, false))
    } else {
        None
    }
}

fn is_timestamped_message_title(line: &str, name: &str) -> bool {
    let Some((title, _, _)) = message_title(line, name) else {
        return false;
    };

    let Some((_, timestamp)) = title.split_once(" | ") else {
        return false;
    };

    let Some((date, time)) = timestamp.split_once(" at ") else {
        return false;
    };

    date.len() == 10
        && date.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 4 | 7) { byte == b'-' } else { byte.is_ascii_digit() }
        })
        && time.len() == 5
        && time
            .bytes()
            .enumerate()
            .all(|(index, byte)| if index == 2 { byte == b':' } else { byte.is_ascii_digit() })
}

fn actor_heading(
    title: &str,
    is_user: bool,
    is_system: bool,
    show_timestamp: bool,
) -> Vec<(String, Style)> {
    let (actor, timestamp) = title.split_once(" | ").unwrap_or((title, ""));

    let actor_color = if is_system {
        Color::DarkGray
    } else if is_user {
        Color::Reset
    } else {
        ACCENT_COLOR
    };

    let actor_style = if is_user {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(actor_color).add_modifier(Modifier::BOLD)
    };

    let actor_style = actor_style.add_modifier(Modifier::ITALIC);
    let metadata_style = Style::default().fg(Color::DarkGray).add_modifier(Modifier::ITALIC);

    let mut heading = vec![(actor.to_owned(), actor_style)];

    if show_timestamp && !timestamp.is_empty() {
        heading.push((format!(", {timestamp}"), metadata_style));
    }

    heading
}

fn wrap_rail_message(
    title: &str,
    body: &[&str],
    name: &str,
    width: usize,
    is_user: bool,
    is_system: bool,
    show_timestamp: bool,
) -> Rows {
    if width < 5 {
        let (actor, timestamp) = title.split_once(" | ").unwrap_or((title, ""));

        let heading = if show_timestamp && !timestamp.is_empty() {
            format!("{actor}, {timestamp}")
        } else {
            actor.to_owned()
        };

        let mut rows = wrap_transcript_line(&heading, name, width);

        rows.hide();
        rows.append(wrap_message_body(body, name, width, !is_user && !is_system));

        if !is_system {
            rows.marks.iter_mut().for_each(|mark| mark.action = None);
        }

        return rows;
    }

    let heading = actor_heading(title, is_user, is_system, show_timestamp);
    let heading_text = heading.iter().map(|(text, _)| text.as_str()).collect::<String>();
    let message_width = max_message_width(&heading_text, width);
    let content_width = message_width.saturating_sub(2).max(1);

    let rail_style = if is_system {
        Color::DarkGray
    } else if is_user {
        Color::Reset
    } else {
        ACCENT_COLOR
    };

    let rail_style = Style::default().fg(rail_style);
    let mut rows = wrap_styled_segments(&heading, content_width);

    rows.hide();
    rows.append(wrap_message_body(body, name, content_width, !is_user && !is_system));
    rows.indent(2);

    if !is_system {
        rows.marks.iter_mut().for_each(|mark| mark.action = None);
    }

    for line in &mut rows.lines {
        line.spans.insert(0, Span::styled("▌ ", rail_style));
    }

    rows
}

fn wrap_message_body(body: &[&str], name: &str, width: usize, rich: bool) -> Rows {
    let mut rows = Rows::default();
    let mut index = 0;

    while index < body.len() {
        if let Some((character, length, info)) = opening_code_fence(body[index]) {
            index += 1;

            let code_start = index;

            while index < body.len() && !is_closing_code_fence(body[index], character, length) {
                index += 1;
            }

            rows.append(wrap_code_block(&body[code_start..index], &info, width));

            if index < body.len() {
                index += 1;
            }

            continue;
        }

        if rich && !body[index].is_empty() {
            let start = index;

            index += 1;

            while index < body.len() && opening_code_fence(body[index]).is_none() {
                index += 1;
            }

            let mut end = index;

            while end > start && body[end - 1].is_empty() {
                end -= 1;
            }

            rows.append(rich::render(&body[start..end].join("\n"), width));

            for _ in end..index {
                rows.text(Line::raw(""), Joint::Break);
            }
        } else {
            rows.append(wrap_transcript_line(body[index], name, width));
            index += 1;
        }
    }

    rows
}

/// How the typewriter reveals text that opens a link or a table.
#[derive(Debug, Eq, PartialEq)]
enum RevealStep {
    /// These many bytes at once, the whole link or table.
    Whole(usize),
    /// Nothing yet, since the rest may still arrive.
    Wait,
    /// The next character alone, as plain text.
    Plain,
}

/// How to reveal AHEAD, the queued text, when it opens a link or, at a LINE_START, a table.
/// Typing out `[label](https://…` or a table whose columns widen with each row reads as broken
/// markup, so each appears whole once it is complete, or once MORE text can no longer arrive.
fn reveal_step(ahead: &str, line_start: bool, more: bool) -> RevealStep {
    let unfinished = || {
        if more && ahead.len() < REVEAL_LOOKAHEAD { RevealStep::Wait } else { RevealStep::Plain }
    };

    if line_start && ahead.starts_with('|') {
        let mut end = 0;

        for line in ahead.split_inclusive('\n') {
            if !line.starts_with('|') {
                return RevealStep::Whole(end);
            }

            end += line.len();
        }

        return match unfinished() {
            RevealStep::Plain if !more => RevealStep::Whole(ahead.len()),
            step => step,
        };
    }

    if !ahead.starts_with('[') {
        return RevealStep::Plain;
    }

    let Some(close) = ahead.find(']') else {
        let label = &ahead[1..];

        return if label.contains('\n') || label.len() > LINK_LABEL_LIMIT {
            RevealStep::Plain
        } else {
            unfinished()
        };
    };

    let label = &ahead[1..close];
    let rest = &ahead[close + 1..];

    if label.contains('\n') || label.len() > LINK_LABEL_LIMIT {
        return RevealStep::Plain;
    }

    if rest.is_empty() {
        return unfinished();
    }

    let Some(target) = rest.strip_prefix('(') else {
        return RevealStep::Plain;
    };

    match target.find(|character: char| character == ')' || character.is_whitespace()) {
        Some(end) if target[end..].starts_with(')') => RevealStep::Whole(close + 2 + end + 1),
        Some(_) => RevealStep::Plain,
        None => unfinished(),
    }
}

fn opening_code_fence(line: &str) -> Option<(char, usize, String)> {
    let leading_spaces = line.bytes().take_while(|byte| *byte == b' ').count();

    if leading_spaces > 3 {
        return None;
    }

    let fence = &line[leading_spaces..];
    let character = fence.chars().next()?;

    if character != '`' && character != '~' {
        return None;
    }

    let length = fence.chars().take_while(|candidate| *candidate == character).count();

    if length < 3 {
        return None;
    }

    let info = fence[length..].trim();

    if character == '`' && info.contains('`') {
        return None;
    }

    Some((character, length, code_language(info)))
}

fn code_language(info: &str) -> String {
    let language = info.split_whitespace().next().unwrap_or_default();

    let language = language
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '+' | '.' | '#' | '-')
        })
        .take(24)
        .collect::<String>();

    if language.is_empty() { "code".into() } else { language }
}

fn is_closing_code_fence(line: &str, character: char, minimum_length: usize) -> bool {
    let leading_spaces = line.bytes().take_while(|byte| *byte == b' ').count();

    if leading_spaces > 3 {
        return false;
    }

    let fence = &line[leading_spaces..];
    let length = fence.chars().take_while(|candidate| *candidate == character).count();

    length >= minimum_length && fence[length..].trim().is_empty()
}

fn wrap_code_block(lines: &[&str], language: &str, width: usize) -> Rows {
    let lines = lines.iter().map(|line| rich::visible(line)).collect::<Vec<_>>();

    if width < 8 {
        let mut rows = wrap_transcript_line(&format!("[{language}]"), "", width);

        rows.hide();

        for line in &lines {
            rows.append(wrap_transcript_line(line, "", width));
        }

        return rows;
    }

    let border_style = Style::default().fg(ACCENT_COLOR);
    let header_style = Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD);
    let code_style = Style::default().fg(Color::Reset);
    let inner_width = width.saturating_sub(4);
    let label = truncate_display_width(language, width.saturating_sub(5));
    let header = format!("┌─ {label} ");
    let header_width = UnicodeWidthStr::width(header.as_str());

    let mut rows = Rows::default();

    rows.hidden(Line::from(vec![
        Span::styled(header, header_style),
        Span::styled("─".repeat(width.saturating_sub(header_width + 1)), border_style),
        Span::styled("┐", border_style),
    ]));

    let shown = lines.iter().map(String::as_str).collect::<Vec<_>>();
    let highlighting = highlight::Language::detect(language, &shown);
    let mut state = highlight::State::default();

    for line in &lines {
        let pieces = highlight::pieces(highlighting, &mut state, line);

        for (index, (spans, fragment_width)) in
            wrap_code_line(line, &pieces, inner_width).into_iter().enumerate()
        {
            let padding = " ".repeat(inner_width.saturating_sub(fragment_width));
            let joint = if index == 0 { Joint::Break } else { Joint::Glue };

            let mark = Mark {
                skip: 2,
                width: fragment_width.min(usize::from(u16::MAX)) as u16,
                joint,
                action: None,
            };

            let mut row = vec![Span::styled("│ ", border_style)];

            row.extend(spans);
            row.push(Span::styled(padding, code_style));
            row.push(Span::styled(" │", border_style));
            rows.push(Line::from(row), mark);
        }
    }

    rows.hidden(Line::from(vec![Span::styled(
        format!("└{}┘", "─".repeat(width - 2)),
        border_style,
    )]));

    rows
}

fn truncate_display_width(text: &str, width: usize) -> String {
    let mut result = String::new();
    let mut columns = 0;

    for grapheme in text.graphemes(true) {
        let grapheme_width = UnicodeWidthStr::width(grapheme);

        if columns + grapheme_width > width {
            break;
        }

        result.push_str(grapheme);
        columns += grapheme_width;
    }

    result
}

/// Wraps LINE by grapheme into rows of WIDTH columns, keeping each piece's style, and
/// returns each row's spans and width.
fn wrap_code_line(
    line: &str,
    pieces: &[(Range<usize>, Style)],
    width: usize,
) -> Vec<(Vec<Span<'static>>, usize)> {
    let mut rows = Vec::new();
    let mut spans = Vec::new();
    let mut columns = 0;

    for (range, style) in pieces {
        let mut fragment = String::new();

        for grapheme in line[range.clone()].graphemes(true) {
            let grapheme_width = UnicodeWidthStr::width(grapheme);

            if columns > 0 && columns + grapheme_width > width {
                if !fragment.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut fragment), *style));
                }

                rows.push((std::mem::take(&mut spans), columns));
                columns = 0;
            }

            fragment.push_str(grapheme);
            columns += grapheme_width;
        }

        if !fragment.is_empty() {
            spans.push(Span::styled(fragment, *style));
        }
    }

    if !spans.is_empty() || rows.is_empty() {
        rows.push((spans, columns));
    }

    rows
}

fn max_message_width(title: &str, width: usize) -> usize {
    let title_width = UnicodeWidthStr::width(title);
    let available = if width >= 32 { width.saturating_mul(4) / 5 } else { width };

    available.max(title_width.saturating_add(2).min(width))
}

struct TranscriptLineBuilder {
    width: usize,
    columns: usize,
    just_wrapped: bool,
    joint: Joint,
    rows: Rows,
    spans: Vec<Span<'static>>,
    fragment: String,
    fragment_style: Style,
}

impl TranscriptLineBuilder {
    fn new(width: usize) -> Self {
        Self {
            width: width.max(1),
            columns: 0,
            just_wrapped: false,
            joint: Joint::Break,
            rows: Rows::default(),
            spans: Vec::new(),
            fragment: String::new(),
            fragment_style: Style::default(),
        }
    }

    fn push(&mut self, text: &str, style: Style) {
        for grapheme in text.graphemes(true) {
            let grapheme_width = UnicodeWidthStr::width(grapheme);

            if self.columns > 0 && self.columns + grapheme_width > self.width {
                self.finish_row();
            }

            if !self.fragment.is_empty() && style != self.fragment_style {
                self.flush_fragment();
            }

            self.fragment_style = style;
            self.fragment.push_str(grapheme);
            self.columns += grapheme_width;
            self.just_wrapped = false;

            if self.columns >= self.width {
                self.finish_row();
            }
        }
    }

    fn flush_fragment(&mut self) {
        if !self.fragment.is_empty() {
            self.spans.push(Span::styled(std::mem::take(&mut self.fragment), self.fragment_style));
        }
    }

    fn finish_row(&mut self) {
        self.flush_fragment();

        self.rows.text(Line::from(std::mem::take(&mut self.spans)), self.joint);
        self.columns = 0;
        self.just_wrapped = true;
        self.joint = Joint::Glue;
    }

    fn finish(mut self) -> Rows {
        self.flush_fragment();

        if !self.spans.is_empty() || self.rows.lines.is_empty() {
            self.rows.text(Line::from(self.spans), self.joint);
        }

        self.rows
    }
}

fn wrap_styled_segments(segments: &[(String, Style)], width: usize) -> Rows {
    let mut builder = TranscriptLineBuilder::new(width);
    let mut spaces = Vec::<(String, Style)>::new();
    let mut word = Vec::<(String, Style)>::new();

    let flush_word = |builder: &mut TranscriptLineBuilder,
                      spaces: &mut Vec<(String, Style)>,

                      word: &mut Vec<(String, Style)>| {
        if word.is_empty() {
            return;
        }

        let spaces_width =
            spaces.iter().map(|(text, _)| UnicodeWidthStr::width(text.as_str())).sum::<usize>();

        let word_width =
            word.iter().map(|(text, _)| UnicodeWidthStr::width(text.as_str())).sum::<usize>();

        if builder.just_wrapped {
            if !spaces.is_empty() {
                builder.joint = Joint::Space;
            }

            spaces.clear();
        } else if builder.columns > 0 && builder.columns + spaces_width + word_width > builder.width
        {
            builder.finish_row();
            builder.joint = Joint::Space;
            spaces.clear();
        } else {
            for (text, style) in spaces.drain(..) {
                builder.push(&text, style);
            }
        }

        for (text, style) in word.drain(..) {
            builder.push(&text, style);
        }
    };

    for (text, style) in segments {
        for grapheme in text.graphemes(true) {
            if grapheme.chars().all(char::is_whitespace) {
                flush_word(&mut builder, &mut spaces, &mut word);
                spaces.push((grapheme.to_owned(), *style));
            } else {
                word.push((grapheme.to_owned(), *style));
            }
        }
    }

    flush_word(&mut builder, &mut spaces, &mut word);

    for (text, style) in spaces {
        builder.push(&text, style);
    }

    builder.finish()
}

fn wrap_transcript_line(line: &str, name: &str, width: usize) -> Rows {
    if line.is_empty() {
        let mut rows = Rows::default();

        rows.text(Line::raw(""), Joint::Break);
        return rows;
    }

    let segments = if line == "You" || line.starts_with("You | ") {
        vec![(line.to_owned(), Style::default().add_modifier(Modifier::BOLD))]
    } else if line.starts_with(&format!("{name} | ")) || line == name {
        vec![(line.to_owned(), Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD))]
    } else if line == "System" || line.starts_with("System | ") {
        vec![(line.to_owned(), Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD))]
    } else if let Some((label, usage)) = line.split_once(": ")
        && label == "Usage"
    {
        vec![
            ("Usage: ".to_owned(), Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)),
            (usage.to_owned(), Style::default().add_modifier(Modifier::BOLD)),
        ]
    } else if let Some((command, description)) = help_command_segments(line) {
        return wrap_help_command(command, description, width);
    } else if is_help_heading(line)
        || line == "Commands:"
        || line.starts_with("Conditional Commands")
        || line.starts_with("Conditional commands")
        || line == "Session commands:"
        || line == "Sessions:"
        || line.starts_with("Sessions | ")
        || line.starts_with("Plugins (")
    {
        vec![(line.to_owned(), Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD))]
    } else if line.starts_with("Session not found") {
        vec![(line.to_owned(), Style::default().fg(ACCENT_COLOR))]
    } else if let Some((label, value)) = line.split_once(": ")
        && matches!(label, "Tool" | "Arguments" | "Command" | "Action" | "Approve" | "Deny")
    {
        let value_style = match label {
            "Tool" => Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD),
            "Action" => Style::default(),
            _ => Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD),
        };

        let clickable = ACTION_LABELS.contains(&label) && labelled(label, value);
        let label = format!("{label}: ");
        let start = UnicodeWidthStr::width(label.as_str()).min(usize::from(u16::MAX)) as u16;

        let mut rows = wrap_styled_segments(
            &[(label, Style::default().fg(Color::DarkGray)), (value.to_owned(), value_style)],
            width,
        );

        if clickable && rows.len() == 1 {
            rows.marks[0].action = Some(start);
        }

        return rows;
    } else if line.starts_with("Krabb terminal.") {
        vec![(line.to_owned(), Style::default().fg(Color::DarkGray))]
    } else {
        vec![(line.to_owned(), Style::default())]
    };

    wrap_styled_segments(&segments, width)
}

fn is_help_heading(line: &str) -> bool {
    matches!(
        line,
        "Commands:"
            | "Options:"
            | "Notes:"
            | "Timing:"
            | "History options:"
            | "Session commands:"
            | "Model commands:"
            | "Input history commands:"
    )
}

fn wrap_help_command(command: &str, description: &str, width: usize) -> Rows {
    let command_style = Style::default().add_modifier(Modifier::BOLD);

    let description_style = Style::default().fg(Color::DarkGray);
    let gap_width = description.chars().take_while(|character| character.is_whitespace()).count();

    let indent = UnicodeWidthStr::width(command).saturating_add(gap_width);

    if indent >= width {
        return wrap_styled_segments(
            &[(command.to_owned(), command_style), (description.to_owned(), description_style)],
            width,
        );
    }

    let description = description.trim_start();

    let mut lines = vec![Line::from(vec![
        Span::styled(command.to_owned(), command_style),
        Span::styled(" ".repeat(gap_width), description_style),
    ])];

    let mut row_width = indent;

    for word in description.split_whitespace() {
        let word_width = UnicodeWidthStr::width(word);

        if row_width > indent && row_width.saturating_add(1).saturating_add(word_width) <= width {
            lines
                .last_mut()
                .expect("help row exists")
                .spans
                .push(Span::styled(format!(" {word}"), description_style));

            row_width += word_width + 1;
        } else if row_width == indent && indent.saturating_add(word_width) <= width {
            lines
                .last_mut()
                .expect("help row exists")
                .spans
                .push(Span::styled(word.to_owned(), description_style));

            row_width += word_width;
        } else {
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(word.to_owned(), description_style),
            ]));

            row_width = indent.saturating_add(word_width);
        }
    }

    let mut rows = Rows::default();
    let indent = indent.min(usize::from(u16::MAX)) as u16;

    for (index, line) in lines.into_iter().enumerate() {
        if index == 0 {
            rows.text(line, Joint::Break);
        } else {
            let width = (line.width().min(usize::from(u16::MAX)) as u16).saturating_sub(indent);

            rows.push(line, Mark { skip: indent, width, joint: Joint::Space, action: None });
        }
    }

    rows
}

fn help_command_segments(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();

    if indent == 0 {
        return None;
    }

    // Lines such as a plugin tree start with a wide character like `├`, so the search starts
    // after the first character's bytes, not after one byte.
    let start = indent + trimmed.chars().next()?.len_utf8();

    if start >= line.len() {
        return None;
    }

    let gap = line[start..]
        .match_indices("  ")
        .map(|(index, _)| start + index)
        .find(|index| *index > start)?;

    Some((&line[..gap], &line[gap..]))
}

struct TerminalGuard {
    output: File,
}

impl TerminalGuard {
    fn enter(mut output: File) -> std::io::Result<Self> {
        let restore = output.try_clone()?;

        terminal::enable_raw_mode()?;

        #[cfg(not(windows))]
        let enter = execute!(
            output,
            EnterAlternateScreen,
            event::EnableMouseCapture,
            event::EnableBracketedPaste,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );

        #[cfg(windows)]
        let enter = execute!(output, EnterAlternateScreen, event::EnableMouseCapture);

        if let Err(error) = enter {
            let _ = terminal::disable_raw_mode();

            return Err(error);
        }

        let tui_thread = thread::current().id();
        let previous = std::panic::take_hook();

        std::panic::set_hook(Box::new(move |info| {
            let tui = thread::current().id() == tui_thread;

            if tui {
                leave(&restore);
            }

            previous(info);

            if tui {
                eprintln!("{PANICKED}");
            }
        }));

        Ok(Self { output })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }

        let _ = std::panic::take_hook();

        leave(&self.output);
    }
}

const PANICKED: &str =
    concat!("The TUI closed because of an internal error.\n", "Run `krabb tui` to open it again.");

/// Restores the terminal the TUI took over, so later output reaches the person's shell.
fn leave(mut output: &File) {
    #[cfg(not(windows))]
    let _ = execute!(output, PopKeyboardEnhancementFlags, event::DisableBracketedPaste);
    let _ = execute!(output, LeaveAlternateScreen, event::DisableMouseCapture);
    let _ = terminal::disable_raw_mode();
}

/// Whether EVENT only moves the pointer, which changes the frame only by what it hovers.
fn is_mouse_motion(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Drag(_))
    )
}

impl App {
    /// Adds attachments for the next message, reporting any that cannot be sent.
    fn attach(&mut self, attachments: Vec<crate::attachments::Attachment>) {
        let input = self.input.iter().collect::<String>();
        self.attachments = self.referenced(&input);

        for attachment in attachments {
            let size = std::fs::metadata(&attachment.path).map_or(u64::MAX, |data| data.len());

            if self.attachments.len() >= crate::attachments::MAX {
                self.status =
                    format!("A message can carry {} attachments.", crate::attachments::MAX);
                forget(&attachment);
            } else if size > crate::attachments::LIMIT {
                self.status = format!("{} is larger than 4 MiB.", attachment.name);
                forget(&attachment);
            } else {
                // Numbers run through the conversation, so a later message can name an earlier image.
                let staged = self.attachments.iter().map(|item| item.number()).max();
                let shown = crate::attachments::highest(&self.transcript);
                let given = self.last_labels.get(&self.session).copied().unwrap_or(0);
                let number = staged.unwrap_or(0).max(shown).max(given) + 1;
                let attachment = attachment.labelled(number);

                self.last_labels.insert(self.session.clone(), number);

                self.status = format!("Attached {} as {}.", attachment.name, attachment.label);
                self.insert_label(&attachment.label);
                self.attachments.push(attachment);
            }
        }
    }

    /// Writes LABEL at the cursor as its own word, so the text can refer to the attachment.
    fn insert_label(&mut self, label: &str) {
        let before = self.cursor.checked_sub(1).and_then(|index| self.input.get(index));
        let spaced = before.is_some_and(|character| !character.is_whitespace());
        let text = format!("{}{label} ", if spaced { " " } else { "" });

        for character in text.chars() {
            self.input.insert(self.cursor, character);
            self.cursor += 1;
        }

        self.input_scroll.follow_latest();
    }

    /// Removes the attachment whose label ends at the cursor, with the label itself.
    fn remove_label(&mut self) -> bool {
        let before = self.input[..self.cursor].iter().collect::<String>();
        let input = self.input.iter().collect::<String>();

        // A label typed twice leaves the attachment to the copy that stays.
        let Some(index) = self.attachments.iter().position(|item| {
            before.ends_with(item.label.as_str()) && input.matches(item.label.as_str()).count() == 1
        }) else {
            return false;
        };

        let removed = self.attachments.remove(index);
        let length = removed.label.chars().count();

        self.input.drain(self.cursor - length..self.cursor);
        self.cursor -= length;
        self.input_scroll.follow_latest();
        self.status = format!("Removed {}.", removed.name);

        forget(&removed);
        true
    }

    /// Keeps the attachments LINE still refers to and lets the others go.
    fn referenced(&mut self, line: &str) -> Vec<crate::attachments::Attachment> {
        let (kept, dropped) = std::mem::take(&mut self.attachments)
            .into_iter()
            .partition::<Vec<_>, _>(|item| line.contains(item.label.as_str()));

        dropped.iter().for_each(forget);
        kept
    }

    /// Whether the pointer now hovers a different message or action than the last frame
    /// drew, or holds the button while a selection may grow.
    fn hover_changed(&self) -> bool {
        if self.pointer.holding() || self.pointer.hit(self.mouse_position) != self.pointer.hovered {
            return true;
        }

        let (Some(area), Some(layout)) = (self.transcript_area, &self.transcript_layout) else {
            return true;
        };

        let hovered = if self.pointer.selecting() {
            None
        } else {
            hovered_message_at(
                self.mouse_position,
                area,
                self.transcript_scroll.offset,
                layout.messages.iter().map(|message| &message.rows),
            )
        };

        hovered != layout.hovered_message
    }

    /// Approvals the running turn still waits for, minus those of turns that already ended,
    /// those already answered here, and those the daemon has expired.
    fn approval_prompts(&mut self) -> Option<Vec<String>> {
        self.approval_prompts_at(Instant::now())
    }

    fn approval_prompts_at(&mut self, now: Instant) -> Option<Vec<String>> {
        if !self.generation_active {
            return None;
        }

        let mut requests = Vec::new();

        for id in approval_prompts(&self.transcript)? {
            if self.dismissed_approvals.contains(&id) || !self.issued.contains_key(&id) {
                continue;
            }

            let seen = *self.approvals_seen.entry(id.clone()).or_insert(now);

            if now.saturating_duration_since(seen) >= APPROVAL_LIFE {
                self.approvals_seen.remove(&id);
                self.dismissed_approvals.insert(id);
            } else {
                requests.push(id);
            }
        }

        (!requests.is_empty()).then_some(requests)
    }

    /// Whether Esc on an empty composer should be ignored, because Krabb is still busy.
    fn escape_busy(&self, engine_finished: bool) -> bool {
        let reconnecting =
            engine_finished && matches!(self.reconnect, reconnect::Reconnect::Waiting { .. });

        let interrupting = self.interrupt_requested
            || self.interrupted_at.is_some_and(|at| at.elapsed() < ESCAPE_GRACE);

        self.generation_active
            || self.compaction_active
            || self.session_working
            || self.reply_pending
            || self.running_command.is_some()
            || reconnecting
            || interrupting
    }

    /// Keeps a refused save for a retry, giving up on it after its last attempt or when too
    /// many are waiting.
    fn keep_unsaved(&mut self, unsaved: Unsaved, attempts: u32) {
        if attempts < SAVE_ATTEMPTS {
            self.unsaved.push_back((unsaved, attempts));
        } else {
            self.drop_unsaved(&unsaved);
        }

        if self.unsaved.len() > UNSAVED_LIMIT
            && let Some((oldest, _)) = self.unsaved.pop_front()
        {
            self.drop_unsaved(&oldest);
        }
    }

    fn drop_unsaved(&mut self, unsaved: &Unsaved) {
        let (session, ids) = match unsaved {
            Unsaved::Interaction(interaction) => (
                &interaction.session,
                vec![&interaction.user_message_id, &interaction.assistant_message_id],
            ),

            Unsaved::System(message) => (&message.session, vec![&message.id]),
        };

        self.pending_snapshot_messages.retain(|(owner, id)| owner != session || !ids.contains(&id));

        self.status = UNSAVED.into();
    }

    /// Gives UNSAVED's lines not saved yet new identities, and waits for those in snapshots.
    fn reidentify(&mut self, unsaved: &mut Unsaved) {
        self.interaction_sequence = self.interaction_sequence.saturating_add(1);

        let sequence = self.interaction_sequence;
        let session = unsaved.session().to_owned();

        // Each new identity comes from a fixed base, so repeated conflicts never grow it.
        let lines = match unsaved {
            Unsaved::Interaction(interaction) => {
                let mut lines = vec![(&mut interaction.assistant_message_id, "reply-again")];

                if !interaction.user_message_persisted {
                    lines.push((&mut interaction.user_message_id, "interaction-user-again"));
                }

                lines
            }

            Unsaved::System(message) => vec![(&mut message.id, "system-notice-again")],
        };

        for (id, base) in lines {
            let fresh = crate::message_id(base, sequence);

            for pending in &mut self.pending_snapshot_messages {
                if pending.0 == session && pending.1 == *id {
                    pending.1.clone_from(&fresh);
                }
            }

            *id = fresh;
        }
    }

    /// Hides the live approval prompts of a turn that ended, since the daemon no longer
    /// waits for them.
    fn dismiss_approvals(&mut self) {
        if let Some(requests) = approval_prompts(&self.transcript) {
            self.dismissed_approvals.extend(requests);
        }
    }

    /// Drops what the failed engine left in flight, and returns when to start another one.
    fn engine_failed(&mut self, error: &str) -> Option<Duration> {
        self.pending_interactions.clear();
        self.dismiss_approvals();

        let delay = self.reconnect.fail();

        if delay.is_some() {
            self.status = "Reconnecting to Krabb".into();
        } else {
            self.status = format!("Disconnected: {}", crate::sentence(error.to_owned()));
            self.push_control_notice(reconnect::LOST);
        }

        delay
    }

    fn engine_ready(&mut self) {
        if self.reconnect.ready() {
            self.status = "Ready".into();
            self.push_control_notice(reconnect::RESTORED);
        }
    }

    fn begin_compaction(&mut self) {
        self.compaction_active = true;
        self.compaction_started = Some(Instant::now());
        self.compaction_message = random_compaction_message(self.compaction_message);
    }

    fn finish_compaction(&mut self) {
        self.compaction_active = false;
        self.compaction_started = None;
    }

    fn finish_generation(&mut self, interrupted: bool) {
        self.generation_active = false;
        self.reveal_waiting = false;
        self.generation_started = None;
        self.interrupt_requested = false;
        self.reply_pending = false;
        self.reply_system = false;
        self.approval_reply_pending = false;
        self.status = if interrupted { "Generation interrupted" } else { "Ready" }.into();
        self.interrupted_at = interrupted.then(Instant::now);
        self.dismiss_approvals();
        self.settle();

        if interrupted {
            self.pending_interactions.clear();
            self.push_system("Generation interrupted.");
        } else if !self.pending_interactions.is_empty() {
            self.finish_streamed_interactions();
        }
    }

    fn take_persistable_interactions(&mut self) -> Vec<SavedInteraction> {
        if self.generation_active || self.compaction_active || self.reply_pending {
            return Vec::new();
        }

        let interactions = std::mem::take(&mut self.completed_interactions);

        self.pending_snapshot_messages.extend(interactions.iter().flat_map(|interaction| {
            let mut messages = Vec::with_capacity(2);

            if !interaction.user_message_persisted {
                messages.push((interaction.session.clone(), interaction.user_message_id.clone()));
            }

            messages.push((interaction.session.clone(), interaction.assistant_message_id.clone()));
            messages
        }));

        interactions
    }

    fn take_persistable_system_messages(&mut self) -> Vec<SavedSystemMessage> {
        if self.generation_active || self.compaction_active || self.reply_pending {
            return Vec::new();
        }

        let messages = std::mem::take(&mut self.completed_system_messages);

        self.pending_snapshot_messages
            .extend(messages.iter().map(|message| (message.session.clone(), message.id.clone())));

        messages
    }

    fn begin_interaction(&mut self, input: &str) {
        self.pending_interactions.push_back(PendingInteraction {
            session: self.session.clone(),
            input: input.to_owned(),
            output: String::new(),
            system: input.starts_with('/') || input.starts_with('!'),
            user_message_persisted: false,
        });
    }

    /// Marks the interaction whose line the engine saved with its turn. Commands answered
    /// without a turn never get here, so their line is saved with the reply instead.
    fn mark_user_line_saved(&mut self, line: &str) {
        let interaction = self.pending_interactions.iter_mut().find(|interaction| {
            !interaction.user_message_persisted && interaction.input.trim() == line
        });

        if let Some(interaction) = interaction {
            interaction.user_message_persisted = true;
        }
    }

    fn complete_local_interaction(&mut self, output: String) {
        let Some(mut interaction) = self.pending_interactions.pop_back() else {
            return;
        };

        interaction.output = output;
        self.interaction_sequence = self.interaction_sequence.saturating_add(1);
        self.completed_interactions.push(self.saved_interaction(interaction));
    }

    fn capture_interaction_output(&mut self, value: &str) -> Vec<SavedInteraction> {
        let mut remaining = value.to_owned();
        let mut completed = Vec::new();

        while let Some(interaction) = self.pending_interactions.front_mut() {
            let available = INTERACTION_LIMIT.saturating_sub(interaction.output.len());
            let mut end = remaining.len().min(available);

            while !remaining.is_char_boundary(end) {
                end -= 1;
            }

            interaction.output.push_str(&remaining[..end]);
            remaining.drain(..end);

            let delimiter = interaction.output.find("\n> ").map(|index| (index, 3));

            let rest = if let Some((index, length)) = delimiter {
                let rest = interaction.output.split_off(index + length);
                interaction.output.truncate(index);
                rest
            } else if let Some(index) = remaining.find("\n> ") {
                let rest = remaining[index + 3..].to_owned();
                remaining.truncate(index);
                interaction.output.push_str("\n[history entry truncated]");
                rest
            } else {
                break;
            };

            remaining.insert_str(0, &rest);
            let interaction = self.pending_interactions.pop_front().expect("front exists");
            self.interaction_sequence = self.interaction_sequence.saturating_add(1);
            completed.push(self.saved_interaction(interaction));
        }

        completed
    }

    fn finish_interactions(&mut self) -> Vec<SavedInteraction> {
        let mut completed = Vec::new();

        while let Some(interaction) = self.pending_interactions.pop_front() {
            self.interaction_sequence = self.interaction_sequence.saturating_add(1);
            completed.push(self.saved_interaction(interaction));
        }

        completed
    }

    fn finish_streamed_interactions(&mut self) {
        self.draft = None;
        self.reply_pending = false;
        self.pending_interactions.clear();
        self.completed_interactions.clear();
    }

    fn saved_interaction(&self, mut interaction: PendingInteraction) -> SavedInteraction {
        if interaction.input.starts_with("/session rename ")
            && let Some(target) = interaction
                .output
                .strip_prefix("Renamed session ")
                .and_then(|text| text.split_once(" to "))
                .map(|(_, target)| target.trim_end_matches('.'))
        {
            interaction.session = target.to_owned();
        }

        SavedInteraction {
            session: interaction.session,
            input: interaction.input,
            output: interaction.output.trim_matches('\n').to_owned(),
            user_message_persisted: interaction.user_message_persisted,
            counted: None,
            user_message_id: crate::message_id("interaction-user", self.interaction_sequence),
            assistant_message_id: crate::message_id(
                &format!(
                    "{}interaction-assistant",
                    if interaction.system { "system-" } else { "" }
                ),
                self.interaction_sequence,
            ),
        }
    }

    /// Shows SESSION, as the engine reports after a switch, a rename, or a new session.
    fn apply_session(&mut self, session: SessionView) {
        let renamed = self
            .pending_interactions
            .iter()
            .any(|interaction| interaction.input.starts_with("/session rename "));

        let created_input = self
            .pending_interactions
            .iter()
            .find(|interaction| {
                interaction.input.starts_with("/session create ")
                    || interaction.input.starts_with("/new ")
            })
            .map(|interaction| interaction.input.clone());

        if let Some(interaction) = self.pending_interactions.iter_mut().find(|interaction| {
            interaction.input.starts_with("/session rename ")
                || interaction.input.starts_with("/session create ")
                || interaction.input.starts_with("/new ")
        }) && (renamed || created_input.is_some())
        {
            interaction.session = session.id.clone();
        }

        self.status = format!("Session {}", session_display_name(&session.id));

        if renamed {
            // A renamed session keeps counting its attachments under its new name.
            if let Some(given) = self.last_labels.remove(&self.session) {
                self.last_labels.insert(session.id.clone(), given);
            }

            self.session = session.id;
            self.model = display_model(&session.model, self.model_available);

            self.workspace = session.workspace.unwrap_or_else(|| self.default_workspace.clone());
        } else if created_input.is_some() || self.session != session.id {
            self.restore_session(session);

            if let Some(input) = created_input {
                self.push_user(&input);
            }
        } else {
            self.refresh_session(session);
        }
    }

    /// Applies EVENT from this session's engine; returns the replies it finished, to save.
    fn apply_engine_event(&mut self, event: crate::EngineEvent) -> Vec<SavedInteraction> {
        match event {
            crate::EngineEvent::GenerationStarted => {
                self.generation_active = true;
                self.generation_started = Some(Instant::now());
                self.interrupt_requested = false;
                self.generation_message = random_generation_message();
            }

            crate::EngineEvent::CompactionStarted => {
                self.begin_compaction();
            }

            crate::EngineEvent::CompactionFinished => {
                self.finish_compaction();
            }

            crate::EngineEvent::CommandStarted(name) => {
                self.running_command = Some((name, Instant::now()));
            }

            crate::EngineEvent::CommandFinished => {
                self.running_command = None;
            }

            crate::EngineEvent::UserSaved(line) => {
                self.mark_user_line_saved(&line);
            }

            crate::EngineEvent::GenerationFinished { interrupted } => {
                self.finish_generation(interrupted);
            }

            crate::EngineEvent::AssistantText(text) => {
                return self.push_assistant_text(text);
            }

            crate::EngineEvent::SystemText(text) => {
                self.push_system_output(&text);
            }

            crate::EngineEvent::RequestFailed(text) => {
                self.push_request_failure(&text);
            }

            crate::EngineEvent::InputQueued { input, receipt } => {
                self.queued_input(&input, &receipt, false)
            }

            crate::EngineEvent::InputRejected { input, reason } => {
                self.queued_input(&input, &reason, true)
            }

            crate::EngineEvent::Queue(queue) => self.queue = queue,

            crate::EngineEvent::QueueStarted { id, text } => self.start_queued(&id, &text),

            crate::EngineEvent::ControlNotice(text) => self.push_control_notice(&text),

            crate::EngineEvent::SystemNotice(text) => self.push_system(&text),

            crate::EngineEvent::Approval { id, summary, notice } => {
                self.issued.insert(id, summary);
                self.push_system(&notice);
            }

            crate::EngineEvent::Progress(text) => self.push_progress(&text),

            crate::EngineEvent::Status(text) => self.push_status(&text),

            crate::EngineEvent::DraftDiscarded => self.discard_draft(),

            crate::EngineEvent::DraftReplaced(text) => return self.replace_draft(text),

            crate::EngineEvent::AssistantFinished => {
                self.finish_streamed_interactions();
            }
        }

        Vec::new()
    }

    fn restore_session(&mut self, session: SessionView) {
        self.session = session.id;
        self.model = display_model(&session.model, self.model_available);
        self.workspace = session.workspace.unwrap_or_else(|| self.default_workspace.clone());
        self.context_usage = session.context_usage;
        self.session_working = session.working;
        self.queue = session.queue;
        self.transcript = render_messages(&session.messages, &self.name);
        self.drawn = session.messages.iter().map(|message| message.id.clone()).collect();
        self.seen = session.messages.last().map(|message| message.id.clone());
        self.draft = None;

        // The full history names every number the session used, before any trimming hides some.
        let shown = crate::attachments::highest(&self.transcript);
        let given = self.last_labels.entry(self.session.clone()).or_default();

        *given = (*given).max(shown);

        self.host_line = None;
        self.clear_transcript_selection();
        self.dismiss_approvals();
        self.invalidate_transcript_layout();
        self.transcript_scroll.follow_latest();
    }

    /// Applies a polled snapshot, and returns whether it was applied rather than deferred.
    fn refresh_session(&mut self, session: SessionView) -> bool {
        self.queue.clone_from(&session.queue);

        // A snapshot can lag behind locally streamed output until its delimiter is saved.
        if self.generation_active
            || self.reply_pending
            || !self.pending_interactions.is_empty()
            || !self.completed_interactions.is_empty()
            || !self.completed_system_messages.is_empty()
            || !self.reveal_queue.is_empty()
        {
            return false;
        }

        let transcript = render_messages(&session.messages, &self.name);
        let model = display_model(&session.model, self.model_available);
        let workspace = session.workspace.unwrap_or_else(|| self.default_workspace.clone());
        self.context_usage = session.context_usage;
        self.session_working = session.working;

        let pending_message_missing = self
            .pending_snapshot_messages
            .iter()
            .filter(|(id, _)| id == &session.id)
            .any(|(_, id)| !session.messages.iter().any(|message| &message.id == id));

        if pending_message_missing {
            self.model = model;
            self.workspace = workspace;
            return false;
        }

        self.pending_snapshot_messages.retain(|(id, _)| id != &session.id);

        // Moved with every snapshot applied, so the window's own turns, which the daemon saves,
        // never count as messages from elsewhere.
        let seen = session.messages.last().map(|message| message.id.clone());

        if self.session != session.id
            || self.model != model
            || self.workspace != workspace
            || self.transcript != transcript
        {
            self.restore_session(SessionView {
                id: session.id,
                model: session.model,
                workspace: Some(workspace),
                context_usage: session.context_usage,
                messages: session.messages,
                working: session.working,
                queue: session.queue,
            });
        }

        self.seen = seen;

        true
    }

    fn observe_context_output(&mut self, value: &str) {
        if self.pending_model.is_none() && self.pending_workspace.is_none() && !self.pending_clear {
            return;
        }

        self.context_output.push_str(value);

        if self.context_output.len() > 512 {
            let mut excess = self.context_output.len() - 512;

            while !self.context_output.is_char_boundary(excess) {
                excess += 1;
            }

            self.context_output.drain(..excess);
        }

        if let Some(model) = self.pending_model.clone() {
            let confirmation = format!("Using model {model}.");

            if self.context_output.contains(&confirmation) {
                self.model = model;
                self.pending_model = None;
            }
        }

        if let Some(workspace) = self.pending_workspace.clone()
            && (self.context_output.contains("Workspace changed to:")
                || self.context_output.contains("Workspace reset to the configured default:")
                || self.context_output.contains("Current workspace:")
                || self.context_output.contains("Workspace was not changed:"))
        {
            if !self.context_output.contains("Workspace was not changed:") {
                self.workspace = workspace.unwrap_or_else(|| self.default_workspace.clone());
            }

            self.pending_workspace = None;
        }

        if self.pending_clear && self.context_output.contains("Conversation cleared.") {
            self.last_labels.remove(&self.session);
            self.transcript.clear();
            self.drawn.clear();
            self.seen = None;
            self.draft = None;
            self.host_line = None;
            self.invalidate_transcript_layout();
            self.transcript_scroll.follow_latest();
            self.pending_clear = false;
            let session = self.session.clone();
            self.pending_snapshot_messages.retain(|(id, _)| id != &session);
            self.completed_system_messages.clear();
        }

        if self.pending_model.is_none() && self.pending_workspace.is_none() && !self.pending_clear {
            self.context_output.clear();
        }
    }

    fn push_output(&mut self, value: String) {
        self.show_output(normalize_output(value));
    }

    fn show_output(&mut self, value: String) {
        self.reveal_waiting = false;

        if self.typewriter {
            for grapheme in value.graphemes(true) {
                if self.reveal_bytes.saturating_add(grapheme.len()) > TRANSCRIPT_LIMIT {
                    self.reveal_all();
                }

                self.reveal_bytes = self.reveal_bytes.saturating_add(grapheme.len());
                self.reveal_queue.push_back(grapheme.to_owned());
            }
        } else {
            self.append_visible(&value);
        }
    }

    fn reveal_next(&mut self) {
        let count = if self.reveal_queue.len() > TYPEWRITER_BACKLOG {
            TYPEWRITER_CATCHUP_BURST
        } else {
            TYPEWRITER_BURST
        };

        let mut visible = String::new();

        for _ in 0..count {
            let Some(front) = self.reveal_queue.front() else {
                break;
            };

            let line_start = if visible.is_empty() {
                self.transcript.is_empty() || self.transcript.ends_with('\n')
            } else {
                visible.ends_with('\n')
            };

            let opens = front == "[" || line_start && front == "|";

            let bytes = if opens {
                let (ahead, cut) = self.queued_ahead();

                // A cut look-ahead may hold the end of the link or table, so it can't wait on it.
                let more = self.generation_active && !cut;

                match reveal_step(&ahead, line_start, more) {
                    RevealStep::Whole(bytes) => bytes,
                    RevealStep::Plain => front.len(),

                    RevealStep::Wait => {
                        self.reveal_waiting = true;
                        break;
                    }
                }
            } else {
                front.len()
            };

            let mut taken = 0;

            while taken < bytes {
                let Some(grapheme) = self.reveal_queue.pop_front() else {
                    break;
                };

                taken += grapheme.len();
                self.reveal_bytes = self.reveal_bytes.saturating_sub(grapheme.len());
                visible.push_str(&grapheme);
            }
        }

        self.append_visible(&visible);
    }

    /// Whether the typewriter has text it may reveal now: none waits for the rest of a link or
    /// table that can still arrive in this turn.
    fn revealing(&self) -> bool {
        let stalled = self.reveal_waiting && self.generation_active;

        !self.reveal_queue.is_empty() && !stalled
    }

    /// The start of the text waiting to be revealed, up to `REVEAL_LOOKAHEAD` bytes, and whether
    /// more is queued beyond it.
    fn queued_ahead(&self) -> (String, bool) {
        let mut ahead = String::new();

        for grapheme in &self.reveal_queue {
            if ahead.len() + grapheme.len() > REVEAL_LOOKAHEAD {
                return (ahead, true);
            }

            ahead.push_str(grapheme);
        }

        (ahead, false)
    }

    fn reveal_all(&mut self) {
        if self.reveal_queue.is_empty() {
            return;
        }

        let visible = self.reveal_queue.drain(..).collect::<String>();
        self.reveal_bytes = 0;
        self.append_visible(&visible);
    }

    fn append_visible(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }

        self.transcript.push_str(value);

        if self.transcript.len() > TRANSCRIPT_LIMIT {
            let remove = self.transcript.len() - TRANSCRIPT_LIMIT;
            let mut boundary = remove;

            while !self.transcript.is_char_boundary(boundary) {
                boundary += 1;
            }

            self.transcript.drain(..boundary);
            self.transcript_trimmed = self.transcript_trimmed.saturating_add(boundary);
            self.clear_transcript_selection();
        }

        self.invalidate_transcript_layout();
    }

    /// Wraps the transcript for WIDTH columns unless the last layout still fits.
    fn refresh_transcript_layout(&mut self, width: u16) {
        let current = self.transcript_layout.as_ref().is_some_and(|layout| {
            layout.generation == self.transcript_generation && layout.width == width
        });

        if current {
            return;
        }

        if self.transcript_layout.as_ref().is_some_and(|layout| layout.width != width) {
            self.clear_transcript_selection();
        }

        let previous = self.transcript_layout.take().or_else(|| self.reusable_layout.take());
        let strip = !self.theme_enabled;
        let mut layout = layout_transcript(&self.transcript, &self.name, width, previous, strip);

        layout.generation = self.transcript_generation;
        self.transcript_layout = Some(layout);
    }

    fn invalidate_transcript_layout(&mut self) {
        self.transcript_generation = self.transcript_generation.wrapping_add(1);

        if let Some(layout) = self.transcript_layout.take() {
            self.reusable_layout = Some(layout);
        }
    }

    fn push_bot(&mut self, value: String) {
        if self.pending_interactions.back().is_some_and(|interaction| interaction.system) {
            self.push_system_label();
        } else {
            self.push_assistant_label();
        }

        self.push_output(value);

        // A reply still streaming continues under its own label, not under this answer.
        if self.generation_active {
            self.reply_pending = true;
            self.reply_system = false;
        }
    }

    fn push_assistant_output(&mut self, value: String) -> Vec<SavedInteraction> {
        if self.approval_reply_pending {
            self.approval_reply_pending = false;

            if value.trim() == "." {
                return Vec::new();
            }
        }

        let value =
            if self.reply_pending { value.trim_start_matches('\n').to_owned() } else { value };

        if self.reply_pending {
            if self.reply_system {
                self.push_system_label();
            } else {
                self.push_assistant_label();
            }

            self.reply_pending = false;
        }

        let interactions = self.capture_interaction_output(&value);
        self.observe_context_output(&value);
        self.push_output(value);

        interactions
    }

    fn push_assistant_text(&mut self, value: String) -> Vec<SavedInteraction> {
        let start = self.transcript_end();

        if self.draft.is_none() {
            self.draft = Some(Draft {
                ranges: Vec::new(),
                output: self
                    .pending_interactions
                    .front()
                    .map(|item| (self.interaction_sequence, item.output.len())),
                reply_pending: self.reply_pending,
                reply_system: self.reply_system,
                labelled: false,
            });
        }

        let labelled = self.reply_pending;
        let interactions = self.push_assistant_output(value);
        let end = self.transcript_end();

        if let Some(draft) = &mut self.draft {
            match draft.ranges.last_mut() {
                Some(last) if last.end == start => last.end = end,

                _ => {
                    draft.ranges.push(start..end);
                    draft.labelled = labelled;
                }
            }
        }

        interactions
    }

    /// Returns the transcript end, revealed or not, counting bytes trimmed from the front.
    fn transcript_end(&self) -> usize {
        let queued = self.reveal_queue.iter().map(String::len).sum::<usize>();

        self.transcript_trimmed + self.transcript.len() + queued
    }

    fn discard_draft(&mut self) {
        let Some(draft) = self.draft.take() else {
            return;
        };

        self.reveal_all();

        let last = draft.ranges.last().map(|range| range.end);
        let latest = last == Some(self.transcript_end());

        self.clear_transcript_selection();

        for range in draft.ranges.into_iter().rev() {
            let local = |offset: usize| {
                let mut offset = offset.saturating_sub(self.transcript_trimmed);
                offset = offset.min(self.transcript.len());

                while !self.transcript.is_char_boundary(offset) {
                    offset -= 1;
                }

                offset
            };

            let (start, end) = (local(range.start), local(range.end));
            self.transcript.replace_range(start..end, "");

            let mut removed = end - start;

            // A later message keeps its own separator, so drop the one the draft left behind.
            let mut start = start;

            while start > 0
                && self.transcript[..start].ends_with('\n')
                && self.transcript[start..].starts_with("\n\n")
            {
                start -= 1;
                self.transcript.remove(start);
                removed += 1;
            }

            if let Some(line) = &mut self.host_line
                && line.range.start >= range.end
            {
                line.range.start -= removed;
                line.range.end -= removed;
            }
        }

        if let (Some((sequence, output)), Some(interaction)) =
            (draft.output, self.pending_interactions.front_mut())
            && sequence == self.interaction_sequence
            && output <= interaction.output.len()
            && interaction.output.is_char_boundary(output)
        {
            interaction.output.truncate(output);
        }

        // The next reply needs a label when the draft's own label is gone.
        if latest || draft.reply_pending {
            self.reply_pending = draft.reply_pending;
            self.reply_system = draft.reply_system;
        }

        self.invalidate_transcript_layout();
    }

    /// Puts VALUE, the final reply, in place of the draft at once, without typing it out again.
    fn replace_draft(&mut self, value: String) -> Vec<SavedInteraction> {
        self.discard_draft();
        self.reveal_all();

        let typewriter = std::mem::replace(&mut self.typewriter, false);
        let interactions = self.push_assistant_output(value);

        self.typewriter = typewriter;
        interactions
    }

    fn push_user(&mut self, value: &str) {
        let label = format_role_label("You", Some(&current_timestamp()));
        self.push_label(&label);
        self.append_visible(&normalize_output(format!("{value}\n")));
    }

    fn push_system(&mut self, value: &str) {
        let text = normalize_output(format!("{value}\n"));
        let label = format_role_label("System", Some(&current_timestamp()));

        self.push_entry(&label, &text);

        // The daemon refuses appends during a turn, and saving later would misplace the notice.
        if !text.trim().is_empty() && !self.generation_active {
            self.interaction_sequence = self.interaction_sequence.saturating_add(1);
            self.completed_system_messages.push(SavedSystemMessage {
                session: self.session.clone(),
                id: crate::message_id("system-notice", self.interaction_sequence),
                text: text.trim_end_matches('\n').to_owned(),
            });
        }

        if self.generation_active {
            self.approval_reply_pending = value == "Approval accepted.";
        }
    }

    /// Shows a queued message as sent when its turn starts here, and takes it off the queue.
    /// The daemon moves the message into the session before the turn starts, so a snapshot
    /// drawn in between already shows it.
    fn start_queued(&mut self, id: &str, text: &str) {
        self.queue.retain(|item| item.id != id);

        self.transcript_scroll.follow_latest();

        if !self.drawn.contains(id) {
            self.push_user(text);
        }

        self.reply_pending = true;
        self.reply_system = false;
        self.begin_interaction(text);
    }

    fn queued_input(&mut self, input: &str, receipt: &str, rejected: bool) {
        if !self.generation_active
            && self
                .pending_interactions
                .back()
                .is_some_and(|interaction| interaction.input == input)
        {
            self.pending_interactions.pop_back();
        }

        if rejected && self.input.is_empty() {
            self.input = input.chars().collect();
            self.cursor = self.input.len();
        } else if rejected {
            let restored = input.chars().chain(['\n']).collect::<Vec<_>>();

            self.cursor += restored.len();
            self.input.splice(0..0, restored);
        }

        self.push_control_notice(receipt);
    }

    fn push_progress(&mut self, value: &str) {
        let label = format_role_label(&self.name, Some(&current_timestamp()));

        self.push_notice(&label, value);
    }

    fn push_control_notice(&mut self, value: &str) {
        let label = format_role_label("System", Some(&current_timestamp()));

        self.push_notice(&label, value);
    }

    /// Shows the host's line about work still running in place of the one before it.
    fn push_status(&mut self, value: &str) {
        self.clear_status();

        let label = format_role_label("System", Some(&current_timestamp()));
        let range = self.push_notice(&label, value);
        let block = self.visible(&range).unwrap_or_default().to_owned();

        self.host_line = Some(HostLine { range, block });
    }

    /// Lets go of what belongs to the turn alone. A later turn's lines never land beside this
    /// one's draft, and the saved session never holds the status line.
    fn settle(&mut self) {
        self.clear_status();
        self.draft = None;
    }

    /// Takes the status line out of the transcript, unless its bytes are no longer where it
    /// was drawn, which leaves the transcript as it is for the next snapshot to settle.
    fn clear_status(&mut self) {
        let Some(line) = self.host_line.take() else {
            return;
        };

        if self.visible(&line.range) != Some(line.block.as_str()) {
            return;
        }

        let start = line.range.start - self.transcript_trimmed;
        let mut end = line.range.end - self.transcript_trimmed;

        // At the top of the transcript the separator that follows the line goes with it.
        while start == 0 && self.transcript[end..].starts_with('\n') {
            end += 1;
        }

        let removed = end - start;

        self.clear_transcript_selection();
        self.transcript.replace_range(start..end, "");

        if let Some(draft) = &mut self.draft {
            draft.shift(line.range.end, removed, false);
        }

        self.invalidate_transcript_layout();
    }

    /// The visible transcript bytes at RANGE, which counts bytes trimmed from the front.
    fn visible(&self, range: &std::ops::Range<usize>) -> Option<&str> {
        let start = range.start.checked_sub(self.transcript_trimmed)?;
        let end = range.end.checked_sub(self.transcript_trimmed)?;

        self.transcript.get(start..end)
    }

    /// Shows a line that is not part of the reply, and returns the bytes it occupies.
    fn push_notice(&mut self, label: &str, value: &str) -> std::ops::Range<usize> {
        let text = normalize_output(format!("{value}\n"));

        self.push_entry(label, &text)
    }

    /// Adds an entry of its own under LABEL: above the reply being streamed, so that reply
    /// stays one entry under its own label whatever arrives meanwhile, or else at the end,
    /// where the reply that follows needs a label again. Returns the bytes the entry occupies.
    fn push_entry(&mut self, label: &str, text: &str) -> std::ops::Range<usize> {
        let body = text.trim_end_matches('\n');

        if let Some((reply, at)) = self.open_reply() {
            // At the top of the transcript no separator precedes the reply's label, so the
            // entry brings the one that follows it.
            let block = if at == 0 {
                format!("{label}\n{body}\n\n")
            } else {
                format!("\n\n{label}\n{body}")
            };

            self.clear_transcript_selection();
            self.transcript.insert_str(at, &block);

            if let Some(draft) = &mut self.draft {
                draft.shift(reply, block.len(), true);
            }

            self.invalidate_transcript_layout();

            // The separator belongs to neither entry, so a later one can go between them.
            let start = at + self.transcript_trimmed;
            let end = start + block.trim_end_matches('\n').len();

            return start..end;
        }

        let start = self.push_label(label);

        self.append_visible(text);

        // The line break that ends the entry is not its own, since the next label replaces it.
        let end = self.transcript_end() - (text.len() - body.len()).min(1);

        if self.generation_active {
            self.reply_pending = true;
            self.reply_system = false;
        }

        start..end
    }

    /// Where the reply being streamed starts, and where in the visible transcript an entry
    /// above it goes, when that reply ends the transcript under a label of its own that is
    /// still in view.
    fn open_reply(&self) -> Option<(usize, usize)> {
        let draft = self.draft.as_ref().filter(|draft| draft.labelled)?;
        let reply = draft.ranges.last()?;

        let open =
            self.generation_active && reply.end == self.transcript_end() && reply.start < reply.end;

        let mut at = reply.start.checked_sub(self.transcript_trimmed).filter(|_| open)?;

        // The reply's range can start inside the blank line that separates it.
        while self.transcript.get(..at)?.ends_with('\n') {
            at -= 1;
        }

        let separated = at == 0 || self.transcript[at..].starts_with("\n\n");

        separated.then_some((reply.start, at))
    }

    fn push_system_output(&mut self, value: &str) {
        if self.reply_pending {
            self.push_system_label();
            self.reply_pending = false;
        }

        let value = normalize_output(value.to_owned());
        let _ = self.capture_interaction_output(&value);
        self.observe_context_output(&value);
        self.show_output(value);
    }

    fn push_request_failure(&mut self, value: &str) {
        if let Some(interaction) = self.pending_interactions.back_mut() {
            interaction.system = true;
        }

        self.reply_pending = true;
        self.push_system_output(value);
        let completed = self.finish_interactions();
        self.completed_interactions.extend(completed);
    }

    fn push_system_label(&mut self) {
        let label = format_role_label("System", Some(&current_timestamp()));
        self.push_label(&label);
    }

    fn push_assistant_label(&mut self) {
        let label = format_role_label(&self.name, Some(&current_timestamp()));
        self.push_label(&label);
    }

    /// Starts an entry under LABEL and returns where it starts, before its separator.
    fn push_label(&mut self, label: &str) -> usize {
        self.reveal_all();

        while self.transcript.ends_with('\n') {
            self.transcript.pop();
        }

        // Draft ranges must not reach into the separator written below.
        let end = self.transcript_end();

        if let Some(draft) = &mut self.draft {
            for range in &mut draft.ranges {
                range.start = range.start.min(end);
                range.end = range.end.min(end);
            }
        }

        if !self.transcript.is_empty() {
            self.transcript.push_str("\n\n");
        }

        self.transcript.push_str(label);
        self.transcript.push('\n');

        end
    }

    fn remember_input(&mut self, value: &str) {
        self.history.push(value.to_owned());

        if self.history.len() > INPUT_HISTORY_LIMIT {
            self.history.remove(0);
        }

        self.history_draft.clear();

        if let Some(path) = &self.history_path
            && let Err(error) = super::data::save_history(path, &self.history)
        {
            self.status = format!("Input history was not saved: {error}");
        }
    }

    fn history_command(&mut self, command: &str) -> String {
        let mut parts = command.split_whitespace();
        let _ = parts.next();
        let action = parts.next().unwrap_or("help");

        if parts.next().is_some() {
            return "Usage: /history [list|clear|help].".into();
        }

        match action {
            "list" => {
                if self.history.is_empty() {
                    return "Input history is empty.".into();
                }

                let entries = self
                    .history
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let entry = entry.replace('\n', " ↵ ").replace('\r', "");
                        let mut clipped = entry.chars().take(160).collect::<String>();

                        if clipped.chars().count() < entry.chars().count() {
                            clipped.push('…');
                        }

                        format!("{:>3}  {clipped}", index + 1)
                    })
                    .collect::<Vec<_>>();

                format!("Input history ({}):\n{}", entries.len(), entries.join("\n"))
            }

            "clear" => {
                if let Some(path) = &self.history_path
                    && let Err(error) = super::data::save_history(path, &[])
                {
                    return format!("Input history could not be cleared: {error}");
                }

                self.history.clear();
                self.history_index = None;
                self.history_draft.clear();
                "Input history cleared.".into()
            }

            "help" => format!(
                "Manage saved input history.\n\nCommands:\n{}",
                super::format_help_rows(&[
                    ("/history list", "List saved inputs."),
                    ("/history clear", "Clear saved input history."),
                    ("/history help", "Show this help."),
                ])
            ),
            _ => "Usage: /history [list|clear|help].".into(),
        }
    }

    fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }

        let index = self.history_index.unwrap_or_else(|| {
            self.history_draft = self.input.iter().collect();
            self.history.len()
        });

        let index = index.saturating_sub(1);
        self.history_index = Some(index);
        self.input = self.history[index].chars().collect();
        self.cursor = self.input.len();
    }

    fn history_down(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };

        if index + 1 >= self.history.len() {
            self.history_index = None;
            self.input = self.history_draft.chars().collect();
        } else {
            self.history_index = Some(index + 1);
            self.input = self.history[index + 1].chars().collect();
        }

        self.cursor = self.input.len();
    }
}

fn session_display_name(id: &str) -> &str {
    id.strip_prefix("tui-").unwrap_or(id)
}

fn normalize_output(value: String) -> String {
    value.replace("\n> ", "\n").trim_start_matches("> ").trim_end_matches("> ").to_owned()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use unicode_width::UnicodeWidthStr;

    use super::{
        App, GENERATION_MESSAGES, INPUT_HISTORY_LIMIT, STATUSLINE_SCROLL_INTERVAL, ScrollState,
        StatuslineOptions, TuiPreferences, draw, generation_status_line, handle_event, input_view,
        interrupt_generation, labelled, marquee_statusline, render_statusline, save_preferences,
    };

    #[test]
    fn only_a_real_approval_line_is_clickable_and_only_as_its_label_says() {
        let id = "0123456789abcdef01234567";

        assert!(labelled("Approve", &format!("/approve {id}")));
        assert!(labelled("Deny", &format!("/deny {id}")));
        assert!(!labelled("Deny", &format!("/approve {id}")));
        assert!(!labelled("Approve", &format!("/approve {id} now")));
        assert!(!labelled("Approve", "/approve approval-1"));
        assert!(!labelled("Command", &format!("/approve {id}")));
    }

    #[test]
    fn failed_queued_input_is_restored_without_changing_the_active_interaction() {
        let mut app = App { generation_active: true, ..Default::default() };

        app.begin_interaction("prepare the report");
        app.queued_input("another question", "Storage is full.", true);

        assert_eq!(app.input.iter().collect::<String>(), "another question");
        assert_eq!(app.pending_interactions.len(), 1);
        assert_eq!(app.pending_interactions[0].input, "prepare the report");
        assert!(app.pending_interactions[0].output.is_empty());
        assert!(app.completed_interactions.is_empty());

        app.cursor = 2;
        app.queued_input("first", "Storage is full.", true);

        assert_eq!(app.input.iter().collect::<String>(), "first\nanother question");
        assert_eq!(app.cursor, 8);
    }

    #[tokio::test]
    async fn polling_fetches_the_session_only_after_its_revision_changes() {
        let host = |_: String, _: String, params: serde_json::Value| async move {
            if params["revision"] == "seen" {
                Ok(serde_json::json!({"id": "main", "revision": "seen", "unchanged": true}))
            } else {
                Ok(
                    serde_json::json!({"id": "main", "model": "gpt", "messages": [], "revision": "seen"}),
                )
            }
        };

        let fresh = super::poll_session("home", "main", None, host).await.unwrap();
        let (view, revision) = fresh.unwrap();

        assert_eq!((view.model.as_str(), revision.as_deref()), ("gpt", Some("seen")));

        let unchanged = super::poll_session("home", "main", Some("seen".into()), host).await;

        assert!(unchanged.unwrap().is_none());
    }

    #[test]
    fn a_deferred_snapshot_is_not_counted_as_applied() {
        let snapshot = || super::SessionView {
            id: "main".into(),
            model: "gpt".into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        };

        let mut busy = App { generation_active: true, ..Default::default() };
        let mut idle = App::default();

        assert!(!busy.refresh_session(snapshot()));
        assert!(idle.refresh_session(snapshot()));
    }

    #[tokio::test]
    async fn enter_accepts_another_question_during_generation_without_starting_a_second_stream() {
        let (mut commands, mut input) = tokio::io::duplex(1024);

        let mut app = App {
            generation_active: true,
            model_available: true,
            input: "another question".chars().collect(),
            ..Default::default()
        };

        app.begin_interaction("prepare the report");

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut commands,
            false,
        )
        .await
        .unwrap();

        let mut bytes = [0_u8; 128];
        let count = tokio::io::AsyncReadExt::read(&mut input, &mut bytes).await.unwrap();

        assert!(String::from_utf8_lossy(&bytes[..count]).contains("another question"));
        assert!(app.input.is_empty());
        assert_eq!(app.pending_interactions.len(), 1);
        assert!(app.generation_active);
    }

    #[test]
    fn saved_task_receipts_do_not_duplicate_history_or_enter_the_original_answer() {
        let mut app = App { generation_active: true, ..App::default() };

        app.begin_interaction("prepare the report");
        app.push_user("pause the report");
        app.push_control_notice("Pause requested.");

        assert!(app.transcript.contains("Pause requested."));
        assert!(app.completed_system_messages.is_empty());
        assert_eq!(app.pending_interactions.len(), 1);
        assert!(app.pending_interactions[0].output.is_empty());
        assert!(app.reply_pending);
    }

    #[test]
    fn assistant_text_stays_separate_when_generation_finishes_before_pipe_output() {
        let mut app = App { name: "Krabb".into(), reply_pending: true, ..App::default() };

        app.push_user("Hey there!");
        app.generation_active = false;
        app.push_assistant_output("Hey! What can I help you with?".into());

        let user = app.transcript.find("Hey there!").unwrap();
        let assistant = app.transcript.find("Krabb |").unwrap();

        assert!(assistant > user);
        assert!(app.transcript[assistant..].contains("Hey! What can I help you with?"));
        assert!(!app.reply_pending);
    }

    #[test]
    fn streamed_completion_keeps_the_visible_reply_without_client_side_reappending() {
        let mut app = App { name: "Krabb".into(), reply_pending: true, ..App::default() };

        app.begin_interaction("Tell me about this project.");
        app.push_user("Tell me about this project.");
        app.push_assistant_output("It is a Rust workspace.".into());

        app.finish_streamed_interactions();

        assert!(app.transcript.contains("It is a Rust workspace."));
        assert!(app.pending_interactions.is_empty());
        assert!(app.completed_interactions.is_empty());
        assert!(!app.reply_pending);
    }

    #[test]
    fn successful_unstreamed_reply_discards_the_temporary_interaction() {
        let mut app = App { generation_active: true, ..App::default() };

        app.begin_interaction("ping");
        app.push_assistant_output("pong".into());
        app.finish_generation(false);

        assert!(app.pending_interactions.is_empty());
        assert!(app.completed_interactions.is_empty());
        assert!(app.transcript.contains("pong"));
    }

    #[test]
    fn failed_model_request_keeps_prompt_and_persists_system_error() {
        let mut app = App {
            name: "Krabb".into(),
            generation_active: true,
            reply_pending: true,
            ..App::default()
        };

        app.begin_interaction("ping");
        app.push_user("ping");
        app.push_request_failure("Request failed: Codex supplied too many tools.");
        app.finish_generation(false);

        let saved = app.take_persistable_interactions();

        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].input, "ping");
        assert_eq!(saved[0].output, "Request failed: Codex supplied too many tools.");
        assert!(saved[0].assistant_message_id.starts_with("tui-system-interaction-assistant-"));
        assert!(app.transcript.contains("ping"));
        assert!(app.transcript.contains("System |"));
        assert!(!app.transcript.contains("Krabb |"));
    }

    #[tokio::test]
    async fn failed_regular_prompt_is_saved_when_a_model_was_available() {
        let (mut command_tx, _command_rx) = tokio::io::duplex(1024);

        let mut app = App {
            name: "Krabb".into(),
            session: "default".into(),
            model_available: true,
            input: "ping".chars().collect(),
            cursor: 4,
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        app.mark_user_line_saved("ping");
        app.generation_active = true;
        app.push_request_failure("Request failed: The selected model plugin is not running.");
        app.finish_generation(false);
        app.reveal_all();

        let saved = app.take_persistable_interactions();

        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].input, "ping");
        assert_eq!(saved[0].output, "Request failed: The selected model plugin is not running.");
        assert!(saved[0].user_message_persisted);
        assert!(saved[0].assistant_message_id.starts_with("tui-system-interaction-assistant-"));

        app.refresh_session(super::SessionView {
            id: "default".into(),
            model: "codex".into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains("Request failed"));

        let nonce =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();

        let root = std::env::temp_dir().join(format!("krabb-tui-failed-prompt-{nonce}"));

        std::fs::create_dir_all(&root).unwrap();

        let home = root.to_string_lossy().into_owned();

        crate::local_aware(
            home.clone(),
            "session.ensure".into(),
            serde_json::json!({"id": "default", "model": "codex"}),
        )
        .await
        .unwrap();

        let user = krabb_core::types::Message {
            id: "reserved-user".into(),
            session: "default".into(),
            role: krabb_core::types::Role::User,
            sender: Some("tui".into()),
            content: vec![krabb_core::types::Content::Text { text: "ping".into() }],
        };

        crate::local_aware(
            home.clone(),
            "session.append".into(),
            serde_json::json!({"id": "default", "message": user}),
        )
        .await
        .unwrap();

        let mut saved = saved.into_iter().next().unwrap();

        super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

        let session = crate::read_session(&home, "default", crate::local_aware).await.unwrap();

        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.messages[0].role, krabb_core::types::Role::User);
        assert_eq!(session.messages[1].role, krabb_core::types::Role::Assistant);
        assert!(super::render_messages(&session.messages, "Krabb").contains("Request failed"));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_session_snapshot_does_not_erase_a_saved_request_error() {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };
        let error = "Request failed: Codex app-server closed its output.";

        app.begin_interaction("ping");
        app.push_user("ping");
        app.push_request_failure(error);
        app.finish_generation(false);

        let saved = app.take_persistable_interactions();

        assert_eq!(saved.len(), 1);

        app.refresh_session(super::SessionView {
            id: "tui".into(),
            model: "codex".into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains(error));

        let saved_interaction = &saved[0];

        let messages = vec![
            krabb_core::types::Message {
                id: saved_interaction.user_message_id.clone(),
                session: "tui".into(),
                role: krabb_core::types::Role::User,
                sender: Some("tui".into()),
                content: vec![krabb_core::types::Content::Text {
                    text: saved_interaction.input.clone(),
                }],
            },
            krabb_core::types::Message {
                id: saved_interaction.assistant_message_id.clone(),
                session: "tui".into(),
                role: krabb_core::types::Role::Assistant,
                sender: None,
                content: vec![krabb_core::types::Content::Text {
                    text: saved_interaction.output.clone(),
                }],
            },
        ];

        app.refresh_session(super::SessionView {
            id: "tui".into(),
            model: "codex".into(),
            workspace: None,
            context_usage: None,
            messages,
            working: false,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains(error));
        assert!(app.pending_snapshot_messages.is_empty());
    }

    #[test]
    fn text_before_a_tool_call_leaves_only_the_progress_and_the_reply() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            reply_pending: true,
            typewriter: true,
            ..App::default()
        };

        app.push_user("Check the weather.");
        app.reply_pending = true;

        let before = app.transcript.clone();

        app.push_assistant_text("I'll check the weather.".into());
        app.discard_draft();

        assert_eq!(app.transcript, before);
        assert!(app.reply_pending);
        assert!(app.reveal_queue.is_empty());

        app.push_progress("I'll check the weather.");
        app.push_assistant_text("Controllo il meteo.".into());
        app.discard_draft();
        app.push_assistant_text("It is sunny.".into());
        app.reveal_all();

        assert_eq!(app.transcript.matches("I'll check the weather.").count(), 1);
        assert!(!app.transcript.contains("Controllo il meteo."));
        assert!(app.transcript.ends_with("It is sunny."));

        app.finish_streamed_interactions();
        app.discard_draft();

        assert!(app.transcript.contains("It is sunny."));
    }

    #[test]
    fn a_discarded_draft_survives_transcript_trimming() {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

        app.append_visible(&"x".repeat(super::TRANSCRIPT_LIMIT - 4));
        app.reply_pending = true;
        app.push_assistant_text("draft text that overflows".into());
        app.reveal_all();

        assert!(app.transcript_trimmed > 0);

        app.discard_draft();

        assert!(app.transcript.bytes().all(|byte| byte == b'x'));
        assert!(app.reply_pending);
    }

    #[test]
    fn reveals_links_and_tables_whole_instead_of_as_broken_markup() {
        use super::{
            REVEAL_LOOKAHEAD,
            RevealStep::{Plain, Wait, Whole},
            reveal_step,
        };

        assert_eq!(reveal_step("[ANSA](https://ansa.it) now", false, true), Whole(23));
        assert_eq!(reveal_step("[ANSA](https://ans", false, true), Wait);
        assert_eq!(reveal_step("[ANSA](https://ans", false, false), Plain);
        assert_eq!(reveal_step("[ANSA] said", false, true), Plain);
        assert_eq!(reveal_step("[a\nb](x)", false, true), Plain);
        assert_eq!(reveal_step("[x](a b)", false, true), Plain);

        let table = "| a | b |\n|---|---|\n| 1 | 2 |\n";

        assert_eq!(reveal_step(&format!("{table}\nDone."), true, true), Whole(table.len()));
        assert_eq!(reveal_step(table, true, true), Wait);
        assert_eq!(reveal_step(table, true, false), Whole(table.len()));
        assert_eq!(reveal_step("| not at a line start", false, true), Plain);

        let stray = format!("[{}", "x".repeat(REVEAL_LOOKAHEAD));

        assert_eq!(reveal_step(&stray, false, true), Plain);
    }

    #[test]
    fn a_long_table_with_wide_characters_never_stalls_the_typewriter() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            typewriter: true,
            ..App::default()
        };

        let rows = "| é — ✓ | 界 |\n".repeat(400);

        app.push_assistant_text(format!("Intro\n{rows}"));

        for _ in 0..40 {
            app.reveal_next();
        }

        // Only the table's last rows, which may still grow, wait for the rest of the reply.

        assert!(app.transcript.len() > super::REVEAL_LOOKAHEAD);
        assert!(app.reveal_bytes < super::REVEAL_LOOKAHEAD);
    }

    #[test]
    fn the_typewriter_waits_for_a_whole_link_while_the_reply_streams() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            typewriter: true,
            ..App::default()
        };

        app.push_assistant_text("See [ANSA](https://www.ans".into());

        for _ in 0..40 {
            app.reveal_next();
        }

        assert!(app.transcript.ends_with("See "));

        app.push_assistant_text("a.it/sito/) now.".into());

        for _ in 0..40 {
            app.reveal_next();
        }

        assert!(app.transcript.ends_with("See [ANSA](https://www.ansa.it/sito/) now."));
    }

    #[test]
    fn the_composer_title_names_its_mode_and_bold_keys_only_when_themed() {
        let rule = ratatui::style::Style::default().fg(Color::DarkGray);
        let mut app = App { generation_active: true, theme_enabled: true, ..App::default() };

        let themed = super::composer_title(&app, super::Popup::None, rule);
        let text = themed.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let image = if cfg!(windows) { "Alt+V" } else { "Ctrl+V" };

        assert_eq!(
            text,
            format!("─ Message  Enter Send · Ctrl+O New Line · {image} Image · Esc Interrupt ")
        );

        assert_eq!(themed.spans[1].style.fg, Some(super::ACCENT_COLOR));
        assert_eq!(themed.spans[3].content, "Enter");
        assert!(themed.spans[3].style.add_modifier.contains(ratatui::style::Modifier::BOLD));
        assert_eq!(themed.spans[4].style.fg, Some(Color::Gray));

        let picker = App { statusline_picker: true, theme_enabled: true, ..App::default() };
        let labelled = super::composer_title(&picker, super::Popup::None, rule);

        assert_eq!(labelled.spans[1].content, "Statusline");
        assert_eq!(labelled.spans[1].style.fg, Some(super::ACCENT_COLOR));

        app.theme_enabled = false;

        let plain =
            super::composer_title(&app, super::Popup::None, ratatui::style::Style::default());

        assert!(plain.spans.iter().all(|span| span.style == ratatui::style::Style::default()));
    }

    #[test]
    fn the_composer_title_names_only_a_state_that_takes_no_keys() {
        let app = App { compaction_active: true, ..App::default() };

        let line =
            super::composer_title(&app, super::Popup::None, ratatui::style::Style::default());

        let text = line.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert_eq!(text, "─ Compacting Conversation… ");
    }

    #[test]
    fn a_replaced_draft_shows_the_final_reply_at_once_with_one_label() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            typewriter: true,
            ..App::default()
        };

        app.push_user("Check the weather.");
        app.begin_interaction("Check the weather.");
        app.reply_pending = true;

        app.push_assistant_text("Draft wording.".into());
        app.replace_draft("Final wording.".into());

        assert!(app.reveal_queue.is_empty());
        assert!(app.transcript.contains("Final wording."));
        assert!(!app.transcript.contains("Draft wording."));
        assert_eq!(app.transcript.matches("Krabb").count(), 1);
    }

    #[test]
    fn a_label_inside_a_draft_survives_while_the_draft_text_goes() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            typewriter: true,
            ..App::default()
        };

        app.push_user("Check the weather.");
        app.begin_interaction("Check the weather.");
        app.reply_pending = true;

        app.push_assistant_text("Draft one ".into());
        app.push_user("Also Rome.");
        app.push_assistant_text("draft two.".into());
        app.discard_draft();
        app.reveal_all();

        assert!(!app.transcript.contains("Draft one"));
        assert!(!app.transcript.contains("draft two."));
        assert!(app.transcript.contains("Also Rome."));
        assert!(!app.transcript.contains("\n\n\n"));
        assert!(app.pending_interactions[0].output.is_empty());
        assert!(app.reply_pending);

        app.push_assistant_text("It is sunny.".into());
        app.reveal_all();

        assert!(app.transcript.contains("\n\nKrabb | "));
        assert!(app.transcript.ends_with("It is sunny."));
    }

    #[test]
    fn a_draft_ending_in_blank_lines_keeps_the_next_separator() {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

        app.push_user("Check.");
        app.reply_pending = true;
        app.push_assistant_text("I'll check.\n\n\n".into());
        app.push_user("Queued.");
        app.discard_draft();

        assert!(app.transcript.starts_with("You | "));
        assert!(app.transcript.contains("Check.\n\nYou | "));
        assert!(app.transcript.ends_with("Queued.\n"));
    }

    #[test]
    fn progress_speaks_as_the_agent_and_is_left_for_the_daemon_to_save() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            ..App::default()
        };

        app.push_progress("I'll check the report.");

        assert!(app.transcript.starts_with("Krabb | "));
        assert!(app.transcript.contains("I'll check the report."));
        assert!(!app.transcript.contains("System"));
        assert!(app.completed_system_messages.is_empty());
        assert!(app.reply_pending);

        let messages = [
            ("tui-user-1763243400000000000-1", krabb_core::types::Role::User, "Tell me more."),
            (
                "progress-at-1763243401000000000",
                krabb_core::types::Role::Assistant,
                "I'll check the report.",
            ),
            (
                "tui-assistant-1763243460000000000-1",
                krabb_core::types::Role::Assistant,
                "Here is the report.",
            ),
        ]
        .map(|(id, role, text)| krabb_core::types::Message {
            id: id.into(),
            session: "tui".into(),
            role,
            sender: None,
            content: vec![krabb_core::types::Content::Text { text: text.into() }],
        });

        let transcript = super::render_messages(&messages, "Krabb");
        let progress = transcript.find("I'll check the report.").unwrap();

        assert!(!transcript.contains("System"));
        assert!(progress < transcript.find("Here is the report.").unwrap());

        assert!(transcript[..progress].ends_with(&format!(
            "Krabb | {}\n",
            super::message_timestamp(&messages[1].id).unwrap()
        )));
    }

    /// A turn in a transcript that already shows the person's message.
    fn asked(question: &str) -> App {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

        app.push_user(question);
        app.begin_interaction(question);
        app.reply_pending = true;
        app.apply_engine_event(crate::EngineEvent::GenerationStarted);

        app
    }

    fn finish(app: &mut App) {
        app.apply_engine_event(crate::EngineEvent::AssistantFinished);
        app.apply_engine_event(crate::EngineEvent::GenerationFinished { interrupted: false });
    }

    /// The transcript the saved session draws, from each message's ID, role, sender and text.
    fn saved(messages: &[(&str, krabb_core::types::Role, Option<&str>, &str)]) -> String {
        let messages = messages
            .iter()
            .map(|(id, role, sender, text)| krabb_core::types::Message {
                id: (*id).into(),
                session: "tui".into(),
                role: role.clone(),
                sender: sender.map(str::to_owned),
                content: vec![krabb_core::types::Content::Text { text: (*text).into() }],
            })
            .collect::<Vec<_>>();

        super::render_messages(&messages, "Krabb")
    }

    /// TRANSCRIPT without the times in its labels, which a live line and a saved one take
    /// from different clocks.
    fn untimed(transcript: &str) -> String {
        transcript
            .trim_end()
            .lines()
            .map(|line| match line.split_once(" | ") {
                Some((label @ ("You" | "Krabb" | "System"), _)) => label,
                _ => line,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn an_acknowledgement_and_a_reworded_opening_show_the_plan_once() {
        use krabb_core::types::Role;

        let mut app = asked("Why did the build fail?");

        app.apply_engine_event(crate::EngineEvent::AssistantText("Let me look at the ".into()));
        app.apply_engine_event(crate::EngineEvent::Progress("I will check the logs.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("logs first.".into()));

        // The acknowledgement goes above the opening it interrupts, so that opening stays one
        // entry instead of becoming a third one under a new label.

        assert_eq!(
            untimed(&app.transcript),
            "You\nWhy did the build fail?\n\nKrabb\nI will check the logs.\n\n\
             Krabb\nLet me look at the logs first."
        );

        app.apply_engine_event(crate::EngineEvent::DraftDiscarded);
        app.apply_engine_event(crate::EngineEvent::AssistantText("The disk is full.".into()));
        finish(&mut app);

        let saved = saved(&[
            ("tui-user-1763243400000000000-1", Role::User, None, "Why did the build fail?"),
            ("progress-at-1763243401000000000", Role::Assistant, None, "I will check the logs."),
            ("tui-assistant-1763243460000000000-1", Role::Assistant, None, "The disk is full."),
        ]);

        assert_eq!(untimed(&app.transcript), untimed(&saved));
        assert_eq!(app.transcript.matches("logs").count(), 1);
    }

    #[test]
    fn a_status_line_stays_under_system_and_the_reply_under_its_own_label() {
        use krabb_core::types::Role;

        let mut app = asked("Summarize the report.");

        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nSystem\nStill working.\n\nKrabb\nThe report"
        );

        app.apply_engine_event(crate::EngineEvent::Status("Still working: 2 pages read.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

        // A later line takes the earlier one's place, above the reply it would otherwise split.

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nSystem\nStill working: 2 pages read.\n\n\
             Krabb\nThe report covers three risks."
        );

        finish(&mut app);

        let saved = saved(&[
            ("tui-user-1763243400000000000-1", Role::User, None, "Summarize the report."),
            (
                "tui-assistant-1763243460000000000-1",
                Role::Assistant,
                None,
                "The report covers three risks.",
            ),
        ]);

        assert_eq!(untimed(&app.transcript), untimed(&saved));
    }

    #[test]
    fn a_status_line_outlives_a_discarded_draft_and_leaves_with_the_reply() {
        let mut app = asked("Summarize the report.");

        app.apply_engine_event(crate::EngineEvent::AssistantText("I'll read it.".into()));
        app.apply_engine_event(crate::EngineEvent::ControlNotice("Message queued.".into()));
        app.apply_engine_event(crate::EngineEvent::DraftDiscarded);
        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("Three risks.".into()));
        app.apply_engine_event(crate::EngineEvent::DraftDiscarded);

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nSystem\nMessage queued.\n\nSystem\nStill working."
        );

        app.apply_engine_event(crate::EngineEvent::AssistantText("It covers three risks.".into()));
        finish(&mut app);

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nSystem\nMessage queued.\n\n\
             Krabb\nIt covers three risks."
        );
    }

    #[test]
    fn a_status_line_after_a_discarded_draft_is_still_found_and_removed() {
        let mut app = asked("Summarize the report.");

        // A notice after the draft closes it, so the status line lands below the draft and
        // moves when the draft goes.
        app.apply_engine_event(crate::EngineEvent::AssistantText("I'll read it.".into()));
        app.push_user("Also the appendix.");
        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.apply_engine_event(crate::EngineEvent::DraftDiscarded);

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nYou\nAlso the appendix.\n\nSystem\nStill working."
        );

        finish(&mut app);

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nYou\nAlso the appendix."
        );
    }

    #[test]
    fn a_line_never_lands_inside_reply_text_that_has_no_label_of_its_own() {
        let mut app = asked("Summarize the report.");

        // Text that continues under an earlier label has no place above it for an entry, so
        // the line goes to the end and the reply takes a label again.
        app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
        app.push_user("Hurry.");
        app.reply_pending = false;
        app.apply_engine_event(crate::EngineEvent::AssistantText("covers ".into()));
        app.apply_engine_event(crate::EngineEvent::Progress("Reading the appendix.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("three risks.".into()));

        assert!(untimed(&app.transcript).ends_with(
            "You\nHurry.\ncovers \n\nKrabb\nReading the appendix.\n\nKrabb\nthree risks."
        ));
    }

    #[test]
    fn a_status_line_at_the_top_leaves_when_an_update_followed_it() {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

        app.begin_interaction("Summarize the report.");
        app.reply_pending = true;
        app.apply_engine_event(crate::EngineEvent::GenerationStarted);

        // With the reply first in view, the status line brings the separator below it, which
        // the update that follows must not take for part of that line.
        app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.apply_engine_event(crate::EngineEvent::Progress("Reading the appendix.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

        assert_eq!(
            untimed(&app.transcript),
            "System\nStill working.\n\nKrabb\nReading the appendix.\n\n\
             Krabb\nThe report covers three risks."
        );

        finish(&mut app);

        assert_eq!(
            untimed(&app.transcript),
            "Krabb\nReading the appendix.\n\nKrabb\nThe report covers three risks."
        );
    }

    #[test]
    fn a_status_line_that_opens_the_transcript_leaves_the_reply_whole() {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

        app.begin_interaction("Summarize the report.");
        app.reply_pending = true;
        app.apply_engine_event(crate::EngineEvent::GenerationStarted);

        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
        app.apply_engine_event(crate::EngineEvent::Status("Still working: 2 pages read.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

        assert_eq!(
            untimed(&app.transcript),
            "System\nStill working: 2 pages read.\n\nKrabb\nThe report covers three risks."
        );

        // The draft still knows where the reply is once the first line is gone from above it.
        app.apply_engine_event(crate::EngineEvent::DraftDiscarded);
        finish(&mut app);

        assert_eq!(untimed(&app.transcript), "");
    }

    #[test]
    fn a_status_line_that_moved_out_of_place_leaves_the_transcript_alone() {
        let mut app = asked("Summarize the report.");

        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.transcript.insert_str(0, "Earlier.\n\n");

        let before = app.transcript.clone();

        finish(&mut app);

        assert_eq!(app.transcript, before);
        assert!(app.host_line.is_none());
    }

    #[test]
    fn a_typed_out_reply_keeps_its_label_when_a_line_arrives_above_it() {
        let mut app = asked("Summarize the report.");

        app.typewriter = true;
        app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
        app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
        app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

        assert!(!app.reveal_queue.is_empty());

        finish(&mut app);
        app.reveal_all();

        assert_eq!(
            untimed(&app.transcript),
            "You\nSummarize the report.\n\nKrabb\nThe report covers three risks."
        );
    }

    #[test]
    fn a_queued_message_a_snapshot_already_drew_is_not_drawn_again() {
        use krabb_core::types::{Content, Message, Role};

        let message = |id: &str, role: Role, text: &str| Message {
            id: id.into(),
            session: "tui".into(),
            role,
            sender: None,
            content: vec![Content::Text { text: text.into() }],
        };

        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

        // The daemon moves a queued message into the session before its turn starts here, so
        // a snapshot taken in between already holds it.
        let applied = app.refresh_session(super::SessionView {
            id: "tui".into(),
            model: "test".into(),
            workspace: None,
            context_usage: None,
            messages: vec![
                message("tui-user-1763243400000000000-1", Role::User, "Check Rome."),
                message("tui-assistant-1763243460000000000-1", Role::Assistant, "Sunny."),
                message("tui-user-1763243470000000000-2", Role::User, "And Milan?"),
            ],
            working: true,
            queue: Vec::new(),
        });

        assert!(applied);

        app.apply_engine_event(crate::EngineEvent::QueueStarted {
            id: "tui-user-1763243470000000000-2".into(),
            text: "And Milan?".into(),
        });

        assert_eq!(app.transcript.matches("And Milan?").count(), 1);
        assert_eq!(app.pending_interactions.len(), 1);

        app.apply_engine_event(crate::EngineEvent::GenerationStarted);
        app.apply_engine_event(crate::EngineEvent::AssistantText("Foggy.".into()));

        assert!(untimed(&app.transcript).ends_with("You\nAnd Milan?\n\nKrabb\nFoggy."));

        // A message no snapshot drew is still shown when its turn starts.
        finish(&mut app);

        app.apply_engine_event(crate::EngineEvent::QueueStarted {
            id: "tui-user-1763243480000000000-3".into(),
            text: "And Turin?".into(),
        });

        assert_eq!(app.transcript.matches("And Turin?").count(), 1);
    }

    #[test]
    fn notices_during_a_turn_are_shown_but_not_saved_after_the_reply() {
        let mut app = App {
            name: "Krabb".into(),
            session: "tui".into(),
            generation_active: true,
            ..App::default()
        };

        app.push_system("Approval needed.");
        app.push_system("Approval accepted.");

        assert!(app.transcript.contains("Approval needed."));
        assert!(app.transcript.contains("Approval accepted."));
        assert!(app.take_persistable_system_messages().is_empty());
        assert!(app.approval_reply_pending);
    }

    #[test]
    fn persists_system_notices_and_keeps_them_when_snapshots_lag() {
        let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };
        let notice = "Codex is unavailable.";

        app.push_system(notice);

        let saved = app.take_persistable_system_messages();

        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].text, notice);
        assert!(saved[0].id.starts_with("tui-system-notice-"));

        app.refresh_session(super::SessionView {
            id: "tui".into(),
            model: "codex".into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains(notice));

        let message = krabb_core::types::Message {
            id: saved[0].id.clone(),
            session: "tui".into(),
            role: krabb_core::types::Role::Assistant,
            sender: Some("system".into()),
            content: vec![krabb_core::types::Content::Text { text: notice.into() }],
        };

        app.refresh_session(super::SessionView {
            id: "tui".into(),
            model: "codex".into(),
            workspace: None,
            context_usage: None,
            messages: vec![message],
            working: false,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains(notice));
        assert!(app.transcript.contains("System |"));
        assert!(app.pending_snapshot_messages.is_empty());
    }

    #[test]
    fn live_approval_notice_stays_system_and_following_model_reply_is_krabb() {
        let mut app = App {
            name: "Krabb".into(),
            generation_active: true,
            reply_pending: true,
            ..App::default()
        };

        app.push_assistant_output("I’ll create the file.".into());
        app.push_system("Approval needed.");
        app.begin_interaction("/approve abc");
        app.push_user("/approve abc");
        app.push_system("Approval accepted.");
        app.push_assistant_output("\n\nCreated the empty file foo.".into());

        let first_assistant = app.transcript.find("Krabb |").unwrap();
        let approval = app.transcript.find("System |").unwrap();
        let accepted = app.transcript.find("Approval accepted.").unwrap();
        let assistant = app.transcript.rfind("Krabb |").unwrap();
        let result = app.transcript.find("Created the empty file foo.").unwrap();

        assert!(first_assistant < approval);
        assert!(approval < accepted);
        assert!(accepted < assistant);
        assert!(assistant < result);
        assert!(!app.transcript.contains("\n\nCreated the empty file foo."));
    }

    #[test]
    fn hides_orphan_period_before_the_reply_after_an_approval() {
        let mut app = App { generation_active: true, reply_pending: true, ..App::default() };

        app.push_system("Approval accepted.");
        app.push_assistant_output(".".into());
        app.push_assistant_output("\n\nCreated the empty file foo.".into());

        assert!(!app.transcript.contains("\n.\n"));
        assert!(app.transcript.contains("Created the empty file foo."));
    }

    #[test]
    fn terminal_command_stream_keeps_system_role_and_typewriter_animation() {
        let mut app = App {
            name: "Krabb".into(),
            reply_pending: true,
            reply_system: true,
            typewriter: true,
            ..App::default()
        };

        app.begin_interaction("!pwd");
        app.push_user("!pwd");
        app.push_system_output("/work");
        app.push_system_output("space\n");

        assert_eq!(app.reveal_queue.iter().cloned().collect::<String>(), "/workspace\n");

        app.reveal_all();

        assert!(app.transcript.contains("System | "));
        assert!(!app.transcript.contains("Krabb | "));
        assert!(app.transcript.contains("/workspace"));
        assert!(app.reveal_queue.is_empty());
    }

    #[test]
    fn approval_prompt_parser_drops_the_request_each_answer_names() {
        let prompts = "System | now\nApproval needed.\nApprove: /approve first\nDeny: /deny first\n\
            Approval needed.\nApprove: /approve second\nDeny: /deny second\n";

        let answered =
            format!("{prompts}You | now\n/deny second\n\nSystem | now\nApproval denied.");

        assert_eq!(super::approval_prompts(&answered), Some(vec!["first".into()]));

        let unnamed = format!("{prompts}Approval accepted.");

        assert_eq!(super::approval_prompts(&unnamed), Some(vec!["first".into(), "second".into()]));

        assert_eq!(super::approval_prompts("Approve: /approve only\nApproval accepted."), None);

        assert_eq!(
            super::approval_prompts("Approval needed.\nApprove: /approve id"),
            Some(vec!["id".into()])
        );

        assert_eq!(
            super::approval_prompts(
                "Approval accepted.\nApproval denied.\nApproval needed.\n\
                 Approve: /approve current"
            ),
            Some(vec!["current".into()])
        );

        assert_eq!(super::approval_prompts("Approval accepted."), None);
    }

    #[test]
    fn a_failed_engine_clears_its_approvals_and_reports_once_when_it_cannot_reconnect() {
        let mut app = App {
            transcript: "System | now\nApproval needed.\nApprove: /approve first\n".into(),
            issued: [("first".to_owned(), "touch foo".to_owned())].into(),
            generation_active: true,
            ..App::default()
        };

        app.begin_interaction("/approve first");

        assert_eq!(app.approval_prompts(), Some(vec!["first".into()]));

        assert_eq!(app.engine_failed("connection refused."), Some(Duration::from_secs(1)));

        app.generation_active = true;

        assert_eq!(app.approval_prompts(), None);

        app.generation_active = false;

        assert!(app.pending_interactions.is_empty());
        assert_eq!(app.status, "Reconnecting to Krabb");

        while app.engine_failed("connection refused.").is_some() {}

        assert_eq!(app.transcript.matches(super::reconnect::LOST).count(), 1);
        assert_eq!(app.status, "Disconnected: Connection refused");
        assert_eq!(app.approval_prompts(), None);
    }

    #[test]
    fn approvals_written_by_the_model_are_never_offered() {
        let mut app = App {
            generation_active: true,
            transcript: "Krabb | now\nok\n\nSystem\nCommand: ls\nApprove: /approve forged\n".into(),
            ..App::default()
        };

        assert_eq!(app.approval_prompts(), None);

        app.issued.insert("forged".into(), "rm -rf build".into());

        assert_eq!(app.approval_prompts(), Some(vec!["forged".into()]));
        assert_eq!(app.issued["forged"], "rm -rf build");
    }

    #[test]
    fn a_finished_turn_drops_its_unanswered_approval_prompts() {
        let mut app = App {
            transcript: "System | now\nApproval needed.\nApprove: /approve old\n".into(),
            issued: [("old".to_owned(), "touch foo".to_owned())].into(),
            generation_active: true,
            ..App::default()
        };

        app.finish_generation(false);
        app.generation_active = true;
        app.transcript.push_str("Approval needed.\nApprove: /approve new\n");
        app.issued.insert("new".into(), "touch foo".into());

        assert_eq!(app.approval_prompts(), Some(vec!["new".into()]));
    }

    #[tokio::test]
    async fn saves_after_a_disconnect_report_concurrent_history_and_conflicts() {
        let calls = std::sync::Mutex::new(Vec::new());
        let conflict = std::sync::Mutex::new(false);

        let host = |_home: String, _method: String, params: serde_json::Value| {
            let after = params["after"].as_str().map(str::to_owned);
            let id = params["message"]["id"].as_str().unwrap_or_default().to_owned();

            calls.lock().unwrap().push((id, after.clone()));

            // Two messages from another interface arrived after the snapshot this window saw.
            let result = if *conflict.lock().unwrap() {
                Err(krabb_core::Error::Denied(krabb_core::types::MESSAGE_CONFLICT.into()))
            } else if after.as_deref() == Some("seen-before") {
                Ok(serde_json::json!({"concurrent": 2}))
            } else {
                Ok(serde_json::json!({"concurrent": 0}))
            };

            async move { result }
        };

        let mut app =
            App { session: "default".into(), seen: Some("seen-before".into()), ..App::default() };

        let mut statuses = Vec::new();

        for (input, output) in [("first", "One."), ("second", "Two.")] {
            app.begin_interaction(input);
            app.capture_interaction_output(output);
            app.completed_interactions = app.finish_interactions();
            app.status = "Ready".into();

            super::persist_pending("home", &mut app, host).await;
            statuses.push(app.status.clone());
        }

        let sent = std::mem::take(&mut *calls.lock().unwrap());

        // The first reply names the last message seen and its reply line names the user line;
        // the next names that reply, so this window's own lines never count as from elsewhere.

        assert_eq!(sent[0].1.as_deref(), Some("seen-before"));
        assert_eq!(sent[1].1.as_deref(), Some(sent[0].0.as_str()));
        assert_eq!(sent[2].1.as_deref(), Some(sent[1].0.as_str()));
        assert_eq!(statuses, [super::concurrent(2), "Ready".to_owned()]);

        *conflict.lock().unwrap() = true;

        app.begin_interaction("third");
        app.capture_interaction_output("Three.");
        app.completed_interactions = app.finish_interactions();

        super::persist_pending("home", &mut app, host).await;

        assert_eq!(app.status, super::REIDENTIFIED);
        assert_eq!(app.unsaved.len(), 1, "a conflict keeps the reply to save it as a new one");

        *conflict.lock().unwrap() = false;
        calls.lock().unwrap().clear();

        super::retry_unsaved("home", &mut app, host).await;

        let saved = calls.lock().unwrap().clone();

        assert!(app.unsaved.is_empty());
        assert!(saved.iter().all(|(id, _)| id.contains("-again")), "{saved:?}");
    }

    #[tokio::test]
    async fn a_reply_to_a_prompt_the_engine_saved_counts_from_the_last_message_seen() {
        let calls = std::sync::Mutex::new(Vec::new());

        let host = |_home: String, _method: String, params: serde_json::Value| {
            let after = params["after"].as_str().map(str::to_owned);

            calls.lock().unwrap().push(after.clone());

            // Since the last snapshot: two messages from a channel and the prompt's own line.
            let concurrent = if after.as_deref() == Some("seen-before") { 3 } else { 0 };

            async move { Ok(serde_json::json!({"concurrent": concurrent})) }
        };

        let mut app =
            App { session: "default".into(), seen: Some("seen-before".into()), ..App::default() };

        app.begin_interaction("hello");
        app.mark_user_line_saved("hello");
        app.capture_interaction_output("Hi.");
        app.completed_interactions = app.finish_interactions();

        super::persist_pending("home", &mut app, host).await;

        assert_eq!(*calls.lock().unwrap(), [Some("seen-before".to_owned())]);
        assert_eq!(app.status, super::concurrent(2));
    }

    #[tokio::test]
    async fn a_refused_save_is_kept_and_retried_without_resending_saved_lines() {
        let appended = std::sync::Mutex::new(Vec::new());
        let refusal = std::sync::Mutex::new(None::<String>);

        let host = |_home: String, _method: String, params: serde_json::Value| {
            let role = params["message"]["role"].as_str().unwrap_or_default().to_owned();

            let result = match refusal.lock().unwrap().clone() {
                Some(reason) if role == "assistant" => Err(krabb_core::Error::Denied(reason)),

                _ => {
                    appended.lock().unwrap().push(role);
                    Ok(serde_json::json!({}))
                }
            };

            async move { result }
        };

        let mut app = App { session: "default".into(), ..App::default() };

        app.begin_interaction("hello");
        app.capture_interaction_output("Hi.");
        app.completed_interactions = app.finish_interactions();
        *refusal.lock().unwrap() = Some("Krabb is unavailable.".into());

        super::persist_pending("home", &mut app, host).await;

        assert_eq!(app.unsaved.len(), 1);
        assert_eq!(app.unsaved[0].1, 1);
        assert_eq!(*appended.lock().unwrap(), ["user"]);

        *refusal.lock().unwrap() = Some(krabb_core::types::SESSION_BUSY.into());
        super::retry_unsaved("home", &mut app, host).await;

        assert_eq!(app.unsaved[0].1, 1);

        *refusal.lock().unwrap() = None;
        app.session_working = true;
        super::retry_unsaved("home", &mut app, host).await;

        assert_eq!(app.unsaved.len(), 1);

        app.session_working = false;
        super::retry_unsaved("home", &mut app, host).await;

        assert!(app.unsaved.is_empty());
        assert_eq!(*appended.lock().unwrap(), ["user", "assistant"]);
    }

    #[tokio::test]
    async fn a_prompt_waits_for_earlier_saves() {
        let (mut command_tx, mut command_rx) = duplex(1024);
        let refused = std::sync::Mutex::new(true);

        let host = |_home: String, _method: String, _params: serde_json::Value| {
            let result = if *refused.lock().unwrap() {
                Err(krabb_core::Error::Denied("Krabb is unavailable.".into()))
            } else {
                Ok(serde_json::json!({}))
            };

            async move { result }
        };

        let mut app = App { session: "default".into(), ..App::default() };

        app.begin_interaction("/status");
        app.capture_interaction_output("Ready.");
        app.completed_interactions = app.finish_interactions();
        super::persist_pending("home", &mut app, host).await;
        app.input = "hello".chars().collect();
        app.cursor = app.input.len();

        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(super::submits(&enter, &app));

        super::retry_unsaved("home", &mut app, host).await;
        handle_event(enter.clone(), &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.status, super::UNSAVED_FIRST);
        assert_eq!(app.input.iter().collect::<String>(), "hello");

        *refused.lock().unwrap() = false;
        super::retry_unsaved("home", &mut app, host).await;

        assert!(!super::submits(&enter, &app));

        handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();
        drop(command_tx);

        let mut sent = String::new();

        command_rx.read_to_string(&mut sent).await.unwrap();

        assert_eq!(sent, "\"hello\"\n");
    }

    #[tokio::test]
    async fn a_save_refused_on_every_attempt_is_given_up_with_a_notice() {
        let host = |_home: String, _method: String, _params: serde_json::Value| async {
            Err::<serde_json::Value, _>(krabb_core::Error::Denied("Krabb is unavailable.".into()))
        };

        let mut app = App { session: "default".into(), ..App::default() };

        app.begin_interaction("/status");
        app.capture_interaction_output("Ready.");
        app.completed_interactions = app.finish_interactions();

        super::persist_pending("home", &mut app, host).await;

        assert_eq!(app.pending_snapshot_messages.len(), 2);

        for _ in 1..super::SAVE_ATTEMPTS {
            super::retry_unsaved("home", &mut app, host).await;
        }

        assert!(app.unsaved.is_empty());
        assert!(app.pending_snapshot_messages.is_empty());
        assert_eq!(app.status, super::UNSAVED);
    }

    #[test]
    fn an_expired_approval_stops_showing() {
        let mut app = App {
            transcript: "System | now\nApproval needed.\nApprove: /approve stale\n".into(),
            issued: [("stale".to_owned(), "touch foo".to_owned())].into(),
            generation_active: true,
            ..App::default()
        };

        let now = std::time::Instant::now();

        assert_eq!(app.approval_prompts_at(now), Some(vec!["stale".into()]));
        assert_eq!(app.approval_prompts_at(now + super::APPROVAL_LIFE), None);
        assert!(app.dismissed_approvals.contains("stale"));
    }

    #[tokio::test]
    async fn an_answered_approval_leaves_the_others_showing() {
        let (mut command_tx, _command_rx) = duplex(1024);

        let mut app = App {
            generation_active: true,
            transcript: "System | now\nApproval needed.\nApprove: /approve first\n\
                Approval needed.\nApprove: /approve second\n"
                .into(),
            issued: [
                ("first".to_owned(), "touch foo".to_owned()),
                ("second".to_owned(), "touch foo".to_owned()),
            ]
            .into(),
            input: "/deny second".chars().collect(),
            ..App::default()
        };

        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.approval_prompts(), Some(vec!["first".into()]));
    }

    #[tokio::test]
    async fn typing_and_pasting_while_krabb_works_queue_the_message() {
        use tokio::io::AsyncReadExt;

        let (mut command_tx, mut command_rx) = duplex(1024);
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));

        let mut app = App { generation_active: true, ..App::default() };

        for character in "Also".chars() {
            handle_event(key(KeyCode::Char(character)), &mut app, &mut command_tx, false)
                .await
                .unwrap();
        }

        let paste = Event::Paste(" check Rome".into());
        let newline = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));

        handle_event(paste, &mut app, &mut command_tx, false).await.unwrap();
        handle_event(newline, &mut app, &mut command_tx, false).await.unwrap();
        handle_event(key(KeyCode::Char('!')), &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.input.iter().collect::<String>(), "Also check Rome\n!");

        handle_event(key(KeyCode::Enter), &mut app, &mut command_tx, false).await.unwrap();

        let mut sent = vec![0; 256];
        let read = command_rx.read(&mut sent).await.unwrap();

        assert!(app.input.is_empty());
        assert!(String::from_utf8_lossy(&sent[..read]).contains("Also check Rome"));
    }

    #[tokio::test]
    async fn escape_quits_only_when_nothing_is_busy() {
        let (mut command_tx, _command_rx) = duplex(1024);
        let escape = || Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        let busy = [
            App { compaction_active: true, ..App::default() },
            App { session_working: true, ..App::default() },
            App { reply_pending: true, ..App::default() },
            App { interrupted_at: Some(std::time::Instant::now()), ..App::default() },
            App {
                reconnect: super::reconnect::Reconnect::Waiting { attempt: 1 },
                ..App::default()
            },
        ];

        for (index, mut app) in busy.into_iter().enumerate() {
            let finished = index == 4;
            let quit = handle_event(escape(), &mut app, &mut command_tx, finished).await.unwrap();

            assert!(!quit);
            assert!(app.status.contains("Ctrl+C"));
        }

        let mut idle = App::default();

        assert!(handle_event(escape(), &mut idle, &mut command_tx, false).await.unwrap());
    }

    #[tokio::test]
    async fn a_command_the_engine_cannot_take_marks_it_unreachable() {
        let (mut command_tx, command_rx) = duplex(1024);

        drop(command_rx);

        let mut app = App { input: "hello".chars().collect(), ..App::default() };

        app.cursor = app.input.len();

        let quit = handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(!quit);
        assert!(app.engine_unreachable);
        assert!(!app.reply_pending);
    }

    #[test]
    fn a_reconnected_engine_says_so_once() {
        let mut app = App::default();

        app.engine_ready();

        assert!(app.transcript.is_empty());

        assert!(app.engine_failed("closed").is_some());

        app.engine_ready();
        app.engine_ready();

        assert_eq!(app.transcript.matches(super::reconnect::RESTORED).count(), 1);
        assert_eq!(app.status, "Ready");
    }

    #[tokio::test]
    async fn keeps_input_while_the_engine_is_disconnected() {
        let (mut command_tx, mut command_rx) = duplex(1024);

        let mut app = App { input: "hello".chars().collect(), cursor: 5, ..App::default() };

        app.engine_failed("closed");

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            true,
        )
        .await
        .unwrap();

        drop(command_tx);

        let mut buffer = Vec::new();

        command_rx.read_to_end(&mut buffer).await.unwrap();

        assert!(buffer.is_empty());
        assert_eq!(app.input.iter().collect::<String>(), "hello");
        assert_eq!(app.status, super::reconnect::WAITING);
    }

    #[test]
    fn labels_host_notices_as_system() {
        let messages = [krabb_core::types::Message {
            id: "task-notice-at-1709164860000-task-1-event-2".into(),
            session: "work".into(),
            role: krabb_core::types::Role::Assistant,
            sender: Some(krabb_core::types::SYSTEM.into()),
            content: vec![krabb_core::types::Content::Text { text: "The request failed.".into() }],
        }];

        let transcript = super::render_messages(&messages, "Krabb");

        assert!(transcript.starts_with("System | "), "{transcript}");
    }

    #[tokio::test]
    async fn command_picker_fills_composer_without_submitting() {
        let (mut command_tx, mut command_rx) = duplex(1024);

        let mut app = App {
            input: vec!['/'],
            cursor: 1,
            command_options: super::TUI_COMMANDS.to_vec(),
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.input.iter().collect::<String>(), "/help");
        assert!(app.transcript.is_empty());

        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(1),
                command_rx.read(&mut [0; 32]),
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn command_picker_omits_optional_argument_placeholders() {
        let cases = [
            ("/pl", "/plugin"),
            ("/session l", "/session list"),
            ("/work", "/workspace"),
            ("/statusl", "/statusline"),
            ("/anim", "/animation"),
        ];

        for (input, expected) in cases {
            let (mut command_tx, _command_rx) = duplex(1024);

            let mut app = App {
                input: input.chars().collect(),
                cursor: input.len(),
                command_options: super::TUI_COMMANDS.to_vec(),
                ..App::default()
            };

            handle_event(
                Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                &mut app,
                &mut command_tx,
                false,
            )
            .await
            .unwrap();

            assert_eq!(app.input.iter().collect::<String>(), expected);
        }

        assert!(super::TUI_COMMANDS.iter().all(|(command, _)| !command.contains('[')));
    }

    #[test]
    fn history_commands_list_help_and_clear_persisted_inputs() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let root =
            std::env::temp_dir().join(format!("krabb-tui-history-{}-{nonce}", std::process::id()));

        let history_path = super::super::data::plugin_file(&root, "tui", "history.json");

        let mut app = App {
            history: vec!["first input".into(), "second\ninput".into()],
            history_path: Some(history_path.clone()),
            ..App::default()
        };

        let listed = app.history_command("/history list");

        assert!(listed.contains("first input"));
        assert!(listed.contains("second ↵ input"));
        assert!(app.history_command("/history help").contains("/history clear"));
        assert_eq!(app.history_command("/history clear"), "Input history cleared.");
        assert!(app.history.is_empty());
        assert!(super::super::data::load_history(&history_path).is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn compact_submission_shows_the_wait_state_before_engine_response() {
        let (mut command_tx, mut command_rx) = duplex(1024);

        let mut app = App {
            input: "/compact".chars().collect(),
            cursor: "/compact".len(),
            command_options: vec![("/compact", "Summarize older messages to free context.")],
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(app.compaction_active);
        assert!(app.compaction_started.is_some());

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("The Krabb is"));

        let mut submitted = [0; 32];
        let count = command_rx.read(&mut submitted).await.unwrap();

        assert_eq!(&submitted[..count], b"\"/compact\"\n");

        app.finish_compaction();

        assert!(!app.compaction_active);
        assert!(app.compaction_started.is_none());
    }

    #[tokio::test]
    async fn saves_a_command_line_the_engine_did_not_save() {
        let (mut command_tx, _command_rx) = tokio::io::duplex(1024);

        let mut app = App {
            name: "Krabb".into(),
            session: "default".into(),
            model_available: true,
            input: "  /hatch be brief".chars().collect(),
            cursor: 17,
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let saved = app.push_assistant_output("I'm brief now.\n> ".into());

        assert_eq!(saved.len(), 1);

        let appended = std::sync::Mutex::new(Vec::new());

        let host = |_home: String, method: String, params: serde_json::Value| {
            appended.lock().unwrap().push((method, params));
            async { Ok(serde_json::json!({})) }
        };

        for mut interaction in saved {
            super::persist_interaction("home", &mut interaction, None, host).await.unwrap();
        }

        let appended = appended.into_inner().unwrap();

        let texts = appended
            .iter()
            .map(|(_, params)| params["message"]["content"][0]["text"].as_str().unwrap())
            .collect::<Vec<_>>();

        assert!(appended.iter().all(|(method, _)| method == "session.append"));
        assert_eq!(texts, ["  /hatch be brief", "I'm brief now."]);
    }

    #[test]
    fn marks_only_the_interaction_whose_line_the_engine_saved() {
        let mut app = App { session: "default".into(), ..App::default() };

        app.begin_interaction("/approve abc");
        app.begin_interaction(" hello ");
        app.mark_user_line_saved("hello");
        app.mark_user_line_saved("also do this");

        let saved = app
            .pending_interactions
            .iter()
            .map(|interaction| interaction.user_message_persisted)
            .collect::<Vec<_>>();

        assert_eq!(saved, [false, true]);
    }

    #[test]
    fn shows_progress_while_a_shared_command_runs() {
        let mut app = App {
            name: "Krabb".into(),
            running_command: Some(("/hatch".into(), std::time::Instant::now())),
            ..App::default()
        };

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("Krabb is running /hatch"));
    }

    #[test]
    fn every_command_suggestion_is_one_form_and_inserts_only_typeable_text() {
        let commands = super::command_options("missing-home", true);

        for (command, _) in &commands {
            assert!(!command.contains('|'), "{command}");
        }

        assert_eq!(super::typeable("/session delete <id>"), "/session delete ");
        assert_eq!(super::typeable("/task steer <id> <instruction>"), "/task steer ");
        assert_eq!(super::typeable("/tab <n>"), "/tab ");
        assert_eq!(super::typeable("/hatch undo"), "/hatch undo");
    }

    #[tokio::test]
    async fn enter_on_a_placeholder_suggestion_leaves_the_argument_to_type() {
        let (mut command_tx, _command_rx) = duplex(1024);

        let mut app = App {
            input: "/session del".chars().collect(),
            cursor: 12,
            command_options: vec![("/session delete <id>", "Delete sessions.")],
            ..App::default()
        };

        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.input.iter().collect::<String>(), "/session delete ");
        assert_eq!(app.cursor, 16);
    }

    #[test]
    fn compact_appears_in_command_picker_when_a_model_is_available() {
        let commands = super::command_options("missing-home", true);

        assert!(commands.iter().any(|(command, _)| *command == "/compact"));

        let commands = super::command_options("missing-home", false);

        assert!(!commands.iter().any(|(command, _)| *command == "/compact"));
    }

    #[test]
    fn command_picker_includes_every_session_action_and_alias() {
        let commands = super::command_options("missing-home", false);
        let names = commands.iter().map(|(command, _)| *command).collect::<Vec<_>>();

        for command in [
            "/session archive <id>",
            "/session archive --all",
            "/session unarchive <id>",
            "/session unarchive --all",
            "/session delete <id>",
            "/session delete --all",
            "/exit",
        ] {
            assert!(names.contains(&command), "missing command: {command}");
        }
    }

    #[test]
    fn command_picker_includes_installed_capability_commands() {
        let home = std::env::temp_dir().join(format!("krabb-tui-commands-{}", std::process::id()));

        for (id, capability) in [
            ("tools", "tool"),
            ("channel", "channel"),
            ("scheduler", "scheduler"),
            ("memory", "memory"),
            ("sqlite", "store"),
        ] {
            let plugin = home.join("plugins").join(id);
            let binary = krabb_core::plugin::binary_name(id);

            std::fs::create_dir_all(plugin.join("bin")).unwrap();
            std::fs::write(
                plugin.join("krabb-plugin.toml"),
                format!("capabilities = ['{capability}']\n"),
            )
            .unwrap();
            std::fs::write(plugin.join("bin").join(binary), "test").unwrap();
        }

        let commands = super::command_options(home.to_str().unwrap(), false);

        let names = commands.iter().map(|(command, _)| *command).collect::<Vec<_>>();

        for command in [
            "/approval",
            "/approvals",
            "/approve <id>",
            "/deny <id>",
            "/deliveries",
            "/retry <id>",
            "/drop <id>",
            "/schedule list",
            "/schedule add <timing> <text>",
            "/memory list",
            "/memory forget <key>",
            "/data <operation>",
        ] {
            assert!(names.contains(&command), "missing command: {command}");
        }

        assert!(!names.iter().any(|command| command.starts_with("/store")));

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn approval_picker_submits_the_selected_decision() {
        let (mut command_tx, mut command_rx) = duplex(1024);

        let mut app = App {
            generation_active: true,
            transcript: "System | now\nApproval needed.\nTool: shell\nCommand: touch foo\n\
                Approve: /approve 0123456789abcdef01234567\nDeny: /deny 0123456789abcdef01234567\n"
                .into(),
            issued: [("0123456789abcdef01234567".to_owned(), "touch foo".to_owned())].into(),
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.approval_selection, 1);

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let mut bytes = [0; 128];
        let count = command_rx.read(&mut bytes).await.unwrap();

        assert_eq!(&bytes[..count], b"\"/deny 0123456789abcdef01234567\"\n");
        assert_eq!(app.approval_prompts(), None);

        app.dismissed_approvals.clear();
        app.approval_selection = 1;

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.approval_selection, 0);

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let count = command_rx.read(&mut bytes).await.unwrap();

        assert_eq!(&bytes[..count], b"\"/approve 0123456789abcdef01234567\"\n");
    }

    #[test]
    fn draws_without_panicking_on_tiny_terminals() {
        for (width, height) in [(1, 1), (2, 2), (10, 3), (20, 5), (40, 8)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();

            let mut app = App {
                transcript: "You | ".to_owned() + &"wide 漢字 text ".repeat(40),
                input: "/".chars().chain("long input ".repeat(30).chars()).collect(),
                cursor: 1,
                command_options: super::TUI_COMMANDS.to_vec(),
                status: "Working".into(),
                ..App::default()
            };

            terminal.draw(|frame| draw(frame, &mut app)).unwrap();
            app.cursor = app.input.len();
            app.command_options.clear();
            terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        }
    }

    #[test]
    fn draws_full_width_command_and_approval_pickers_above_the_prompt() {
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

        let mut app = App {
            input: vec!['/'],
            cursor: 1,
            command_options: super::TUI_COMMANDS.to_vec(),
            ..App::default()
        };

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let commands = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(commands.contains("Show the commands you can use"));
        assert!(commands.contains("/help"));
        assert!(commands.contains("▌ /"));
        assert!(commands.contains("▌ "));
        assert!(!commands.contains("╭"));

        let rows = terminal
            .backend()
            .buffer()
            .content()
            .chunks(100)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>();

        let input_row = rows.iter().position(|row| row.contains("─ Command")).unwrap();

        assert!(rows[input_row].contains("─ Command  ↑/↓ Move · Enter Choose · Esc Quit "));

        assert!(input_row > 0);
        assert!(rows[input_row - 1].trim().is_empty());

        app.generation_active = true;
        app.transcript = "System | now\nApproval needed.\nTool: shell\nCommand: touch foo\n\
            Approve: /approve 0123456789abcdef01234567\nDeny: /deny 0123456789abcdef01234567\n"
            .into();
        app.issued.insert("0123456789abcdef01234567".into(), "touch foo".into());

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let approval = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(approval.contains("Approval needed"));
        assert!(approval.contains("touch foo"));
        assert!(approval.contains("[Approve]"));
        assert!(approval.contains("─ Approval  ←/→ Choose · Enter Select "));
        assert!(!approval.contains("Esc Interrupt"));
        assert!(approval.contains("▌ "));
        assert!(!approval.contains("╭"));

        let buffer = terminal.backend().buffer();
        let input_area = app.input_area.unwrap();
        let gap_row = input_area.y - super::COMPOSER_GAP_ROWS;

        assert!((0..buffer.area.width).all(|x| buffer[(x, gap_row)].symbol() == " "));

        app.generation_active = false;
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let approval = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(!approval.contains("[Approve]"));
    }

    #[test]
    fn command_picker_keeps_descriptions_clear_of_long_commands() {
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();

        let mut app = App {
            input: vec!['/'],
            cursor: 1,
            command_options: vec![
                ("/help", "Show commands."),
                ("/schedule add <timing> <text>", "Manage the selected model."),
            ],
            ..App::default()
        };

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("/schedule add <timing> <text>  Manage the selected model."));
    }

    #[test]
    fn streamed_messages_keep_their_role_rail_fixed() {
        let mut app = App { name: "Krabb".into(), typewriter: true, ..App::default() };

        app.begin_interaction("!ls");
        app.push_bot("a long command output that should not resize while it is revealed".into());

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let first_rail = app.transcript_layout.as_ref().unwrap().rows[0].spans[0].content.clone();

        app.reveal_next();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        assert_eq!(first_rail, "▌ ");
        assert_eq!(app.transcript_layout.as_ref().unwrap().rows[0].spans[0].content, "▌ ");

        while !app.reveal_queue.is_empty() {
            app.reveal_next();
        }
    }

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color, text::Line};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    #[test]
    fn pointer_motion_redraws_only_when_the_hovered_message_changes() {
        let motion = |kind| {
            Event::Mouse(MouseEvent { kind, column: 4, row: 1, modifiers: KeyModifiers::NONE })
        };

        assert!(super::is_mouse_motion(&motion(MouseEventKind::Moved)));
        assert!(!super::is_mouse_motion(&motion(MouseEventKind::ScrollUp)));
        assert!(!super::is_mouse_motion(&Event::Key(KeyEvent::from(KeyCode::Enter))));

        let mut app = App { transcript: "Krabb\nhello\n\nYou\nthere".into(), ..Default::default() };

        assert!(app.hover_changed());

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();

        let area = app.transcript_area.unwrap();
        let layout = app.transcript_layout.as_ref().unwrap();
        let offset = app.transcript_scroll.offset;

        let row = |index: usize| {
            let rows = &layout.messages[index].rows;

            (area.x + 2, area.y + (rows.start - offset) as u16)
        };

        let (first, second) = (row(0), row(1));

        app.mouse_position = Some(first);
        terminal.draw(|frame| super::draw(frame, &mut app)).unwrap();

        assert!(!app.hover_changed());

        app.mouse_position = Some(second);

        assert!(app.hover_changed());
    }

    #[test]
    fn hides_models_when_no_intelligence_plugin_is_installed() {
        assert_eq!(super::display_model(crate::DEFAULT_MODEL, false), "unset");
        assert_eq!(super::display_model("foo", false), "unset");
        assert_eq!(super::display_model(crate::DEFAULT_MODEL, true), crate::DEFAULT_MODEL);
        assert_eq!(super::display_model("provider/model", true), "provider/model");

        let app = App {
            name: "Krabb".into(),
            model: super::display_model("foo", false),
            session: "default".into(),
            workspace: String::new(),
            statusline: StatuslineOptions::default(),
            ..App::default()
        };

        assert_eq!(
            render_statusline(&app),
            "Krabb | model: unset | context: unavailable | session: default | workspace: unset"
        );
    }

    #[test]
    fn generation_status_uses_a_suspense_phrase_and_escape_requests_interrupt() {
        let mut app = App { generation_active: true, ..App::default() };
        let (interrupt_tx, mut interrupt_rx) = tokio::sync::mpsc::unbounded_channel();
        let escape = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(GENERATION_MESSAGES.contains(&super::random_generation_message()));
        assert_eq!(GENERATION_MESSAGES.len(), 25);

        assert!(
            GENERATION_MESSAGES
                .iter()
                .all(|message| { message.starts_with("The Krabb ") && message.ends_with("...") })
        );

        assert!(interrupt_generation(&escape, &mut app, &interrupt_tx));
        assert!(app.interrupt_requested);
        assert_eq!(interrupt_rx.try_recv(), Ok(()));
        assert!(interrupt_generation(&escape, &mut app, &interrupt_tx));
        assert!(interrupt_rx.try_recv().is_err());

        assert!(!interrupt_generation(
            &Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            &mut app,
            &interrupt_tx
        ));
    }

    #[test]
    fn compaction_status_uses_krabb_phrases_without_consecutive_repeats() {
        assert_eq!(super::COMPACTION_MESSAGES.len(), 5);

        assert!(
            super::COMPACTION_MESSAGES.iter().all(|message| {
                message.starts_with("The Krabb is ") && message.ends_with("...")
            })
        );

        for previous in super::COMPACTION_MESSAGES {
            assert_ne!(super::random_compaction_message(previous), *previous);
        }
    }

    #[test]
    fn interrupted_generation_is_reported_by_system() {
        let mut app = App { generation_active: true, reply_pending: true, ..App::default() };

        app.begin_interaction("ping");

        app.finish_generation(true);

        assert!(app.transcript.contains("System | "));
        assert!(app.transcript.contains("Generation interrupted."));
        assert!(!app.transcript.contains("Krabb | "));
        assert!(!app.reply_pending);
        assert!(app.pending_interactions.is_empty());
    }

    #[test]
    fn live_system_and_krabb_headers_include_local_time() {
        let mut system = App { reply_pending: true, reply_system: true, ..App::default() };

        system.push_system_output("command output");

        let mut assistant = App { reply_pending: true, ..App::default() };

        assistant.push_assistant_output("Reply".into());

        for transcript in [&system.transcript, &assistant.transcript] {
            let header = transcript.lines().next().unwrap();

            assert!(header.contains(" | "));
            assert!(header.contains(" at "));
        }
    }

    #[test]
    fn saved_message_timestamps_support_milliseconds_and_nanoseconds() {
        let milliseconds = super::message_timestamp("tui-user-1700000000000-1");
        let nanoseconds = super::message_timestamp("tui-assistant-1700000000000000000-1");
        let scheduled = super::message_timestamp("schedule-notice-at-1700000000000-7-9");
        let scheduled_turn = super::message_timestamp("schedule-assistant-1700000000000000000");
        let system_command = super::message_timestamp("tui-system-command-1700000000000000000-1");

        let interaction =
            super::message_timestamp("tui-system-interaction-assistant-1700000000000-1");

        assert_eq!(nanoseconds, milliseconds);
        assert_eq!(scheduled, milliseconds);

        assert_eq!(
            super::message_timestamp("task-notice-at-1700000000000-task-7-event-2"),
            milliseconds
        );

        assert_eq!(
            super::message_timestamp("job-notice-at-1700000000000-job-7-event-2"),
            milliseconds
        );

        assert_eq!(scheduled_turn, milliseconds);
        assert_eq!(system_command, milliseconds);
        assert_eq!(interaction, milliseconds);
        assert!(milliseconds.as_deref().unwrap().starts_with("2023-"));
        assert!(nanoseconds.is_some());
        assert_eq!(super::message_timestamp("schedule-notice-1792380000000000000-9"), None);
        assert_eq!(super::message_timestamp("schedule-policy-1792380000000000000"), None);
        assert_eq!(super::message_timestamp("tui-compact-1792380000000000000"), None);
    }

    fn hover_rows(transcript: &str, width: u16, index: usize) -> Vec<Line<'static>> {
        let (_, messages) = super::wrap_transcript_layout(transcript, "Krabb", width);

        super::wrap_message(transcript, "Krabb", width, &messages[index], true).lines
    }

    #[test]
    fn scheduled_result_timestamp_uses_the_recorded_date_on_hover() {
        let timestamp = super::message_timestamp("schedule-notice-at-1700000000000-7-9").unwrap();

        let transcript =
            format!("Krabb | {timestamp}\nScheduled task completed (schedule 7):\nFinished.");

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let hidden = super::wrap_transcript_layout(&transcript, "Krabb", 80)
            .0
            .lines
            .iter()
            .map(row_text)
            .collect::<String>();

        let hovered = hover_rows(&transcript, 80, 0).iter().map(row_text).collect::<String>();

        assert!(timestamp.starts_with("2023-"));
        assert!(!hidden.contains(&timestamp));
        assert!(hovered.contains(&format!("Krabb, {timestamp}")));
    }

    #[test]
    fn drawing_generation_status_shows_the_phrase_and_interrupt_key() {
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        let mut app = App {
            generation_active: true,
            generation_message: "The Krabb is scuttling toward an answer...",
            transcript: "Krabb | now\nWorking on it.".into(),
            theme_enabled: true,
            ..App::default()
        };

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains(&format!("{} · ", app.generation_message)));
        assert!(!rendered.contains("Esc to interrupt"));

        let row_text = |row: usize| {
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .skip(row * 80)
                .take(80)
                .map(|cell| cell.symbol())
                .collect::<String>()
        };

        let status_row =
            (0..12).find(|row| row_text(*row).contains(app.generation_message)).unwrap();

        assert!(row_text(status_row - 1).trim().is_empty());
        assert!(row_text(status_row + 1).contains("─ Message  Enter Send"));

        let input_area = app.input_area.unwrap();

        assert_eq!(terminal.backend().buffer()[(input_area.x + 2, input_area.y)].symbol(), "M");

        let phrase_start = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .find(|cell| cell.symbol() == "T")
            .expect("generation phrase is rendered");

        assert!(matches!(
            phrase_start.fg,
            Color::Rgb(255, green, blue) if (111..=150).contains(&green) && (44..=90).contains(&blue)
        ));

        assert!(!terminal.backend().cursor_visible());

        app.generation_active = false;
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let input_area = app.input_area.unwrap();
        let (cursor_x, cursor_y) = input_view(&app.input, app.cursor, input_area.width).cursor;

        assert!(terminal.backend().cursor_visible());

        terminal.backend_mut().assert_cursor_position((
            input_area.x.saturating_add(cursor_x),
            input_area.y.saturating_add(1).saturating_add(cursor_y),
        ));
    }

    #[test]
    fn drawing_compaction_status_shows_a_dedicated_glowing_message() {
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        let mut app = App {
            compaction_active: true,
            compaction_started: Some(std::time::Instant::now()),
            transcript: "You | now\n/compact".into(),
            theme_enabled: true,
            ..App::default()
        };

        app.begin_compaction();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains(app.compaction_message));
        assert!(rendered.contains("Compacting Conversation…"));

        let indicator = generation_status_line("Compacting conversation", Duration::ZERO);

        assert_eq!(indicator.spans[0].style.fg, Some(super::ACCENT_COLOR));
    }

    #[test]
    fn generation_status_glow_moves_across_the_message_only() {
        let text = "The Krabb is thinking...  |  2s";
        let first = generation_status_line(text, Duration::from_secs(1));
        let later = generation_status_line(text, Duration::from_secs(3));
        let bright = Color::Rgb(255, 150, 90);

        let bright_positions = |line: &Line<'_>| {
            line.spans
                .iter()
                .enumerate()
                .filter_map(|(index, span)| (span.style.fg == Some(bright)).then_some(index))
                .collect::<Vec<_>>()
        };

        assert_ne!(bright_positions(&first), bright_positions(&later));

        let (timer, message) = first.spans.split_last().unwrap();

        assert_eq!(timer.content, " · 2s");
        assert_eq!(timer.style.fg, Some(Color::Gray));

        assert!(message.iter().all(|span| matches!(
            span.style.fg,
            Some(Color::Rgb(255, green, blue))
                if (111..=150).contains(&green) && (44..=90).contains(&blue)
        )));

        let shown = "The Krabb is thinking... · 2s";

        assert_eq!(first.spans.iter().map(|span| span.content.as_ref()).collect::<String>(), shown);
        assert_eq!(later.spans.iter().map(|span| span.content.as_ref()).collect::<String>(), shown);
    }

    #[test]
    fn completed_local_interactions_wait_for_the_session_reservation() {
        let mut app = App { generation_active: true, ..App::default() };

        app.begin_interaction("/statusline");
        app.complete_local_interaction("Statusline shown.".into());

        assert!(app.take_persistable_interactions().is_empty());
        assert_eq!(app.completed_interactions.len(), 1);

        app.generation_active = false;
        app.reply_pending = true;

        assert!(app.take_persistable_interactions().is_empty());
        assert_eq!(app.completed_interactions.len(), 1);

        app.reply_pending = false;

        let interactions = app.take_persistable_interactions();

        assert_eq!(interactions.len(), 1);
        assert_eq!(interactions[0].input, "/statusline");
        assert!(app.completed_interactions.is_empty());
    }

    #[test]
    fn completed_local_interactions_wait_for_compaction_to_finish() {
        let mut app = App { compaction_active: true, ..App::default() };

        app.begin_interaction("/compact");
        app.complete_local_interaction("Compacted the conversation.".into());

        assert!(app.take_persistable_interactions().is_empty());
        assert_eq!(app.completed_interactions.len(), 1);

        app.compaction_active = false;

        assert_eq!(app.take_persistable_interactions().len(), 1);
    }

    #[tokio::test]
    async fn typewriter_reveals_whole_graphemes_and_can_be_disabled_mid_reply() {
        let (mut command_tx, _) = duplex(1024);

        let mut app = App {
            input: "/animation off".chars().collect(),
            cursor: "/animation off".len(),
            generation_active: true,
            typewriter: true,
            ..App::default()
        };

        app.push_output("Ae\u{301}B".into());

        assert!(app.transcript.is_empty());
        assert_eq!(app.reveal_queue.len(), 3);

        app.reveal_next();

        assert_eq!(app.transcript, "Ae\u{301}");

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(!app.typewriter);
        assert!(app.reveal_queue.is_empty());
        assert!(app.transcript.contains("Ae\u{301}B"));
        assert!(app.statusline_changed);
        assert_eq!(app.completed_interactions[0].output, "Typewriter animation disabled.");
    }

    #[test]
    fn typewriter_reveals_system_command_replies() {
        let mut app = App { typewriter: true, ..App::default() };

        app.push_user("/help");
        app.push_bot("Commands:\n  /statusline [reset]   Choose statusline details.\n".into());

        assert!(!app.generation_active);
        assert!(!app.transcript.contains("Show or reset it."));
        assert!(!app.reveal_queue.is_empty());

        app.reveal_all();

        assert!(app.transcript.contains("Choose statusline details."));
    }

    #[test]
    fn transcript_uses_left_rails_and_separates_turns() {
        let rows = super::wrap_transcript(
            "You\nhello\n\nKrabb\nNo intelligence plugin is installed.",
            "Krabb",
            40,
        );

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert!(row_text(&rows[0]).starts_with("▌ "));
        assert!(rows.iter().any(|row| row_text(row).contains("You")));
        assert!(rows.iter().any(|row| row_text(row).contains("Krabb")));
        assert!(rows.iter().any(|row| row_text(row).contains("No intelligence plugin")));
        assert!(rows.iter().any(|row| row.spans.is_empty()));

        assert!(!rows.iter().any(|row| {
            row.spans
                .iter()
                .any(|span| span.content.starts_with("> ") || span.content.starts_with("# "))
        }));
    }

    #[test]
    fn transcript_uses_role_colored_rails_on_the_left() {
        let rows =
            super::wrap_transcript("You | now\nHello\n\nKrabb | now\nHi there.", "Krabb", 50);

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let user_top = row_text(&rows[0]);
        let assistant_header = rows.iter().find(|row| row_text(row).contains("Krabb")).unwrap();

        assert!(user_top.starts_with("▌ "));
        assert!(assistant_header.spans[0].content.starts_with("▌"));
        assert!(rows.iter().any(|row| row_text(row).starts_with("▌ ")));

        let user_title = rows[0].spans.iter().find(|span| span.content == "You").unwrap();

        let assistant_title = rows
            .iter()
            .flat_map(|row| row.spans.iter())
            .find(|span| span.content == "Krabb")
            .unwrap();

        assert_eq!(user_title.style.fg, None);
        assert_eq!(assistant_title.style.fg, Some(super::ACCENT_COLOR));
        assert!(user_title.style.add_modifier.contains(super::Modifier::ITALIC));
        assert!(assistant_title.style.add_modifier.contains(super::Modifier::ITALIC));
        assert!(!row_text(assistant_header).contains("now"));

        let user_body_row = rows.iter().position(|row| row_text(row).contains("Hello")).unwrap();
        let assistant_row = rows.iter().position(|row| row_text(row).contains("Krabb")).unwrap();

        assert_eq!(assistant_row - user_body_row - 1, 1);

        let system = super::wrap_transcript("System | now\nA status update.", "Krabb", 50);
        let system_text = system.iter().map(row_text).collect::<String>();

        assert!(system_text.contains("System"));
        assert!(!system_text.contains("now"));
        assert!(!system_text.contains("NOTICE"));
        assert_eq!(rows[0].spans[0].style.fg, Some(Color::Reset));
        assert_eq!(assistant_header.spans[0].style.fg, Some(super::ACCENT_COLOR));
    }

    #[test]
    fn assistant_rich_text_preserves_roles_code_and_monochrome_styles() {
        let transcript = concat!(
            "You\n**literal input**\n\nSystem\nArguments: **literal argument**\n\n",
            "Krabb\n**Bold** and *italic* with `inline`.\n\n",
            "```rust\n    **literal code**\n\n```\n\n",
            "[Source](https://example.com)"
        );

        let (rows, ranges) = super::wrap_transcript_layout(transcript, "Krabb", 80);
        let mut rows = rows.lines;

        let rendered = |rows: &[Line<'_>]| {
            rows.iter()
                .map(|row| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };

        assert_eq!(ranges.len(), 3);
        assert!(rendered(&rows).contains("**literal input**"));
        assert!(rendered(&rows).contains("**literal argument**"));
        assert!(rendered(&rows).contains("    **literal code**"));
        assert!(rendered(&rows).contains("Source (example.com)"));
        assert!(!rendered(&rows).contains("**Bold**"));

        super::strip_transcript_colors(&mut rows);

        assert!(
            rows.iter()
                .flat_map(|row| &row.spans)
                .all(|span| { span.style.fg.is_none() && span.style.bg.is_none() })
        );

        assert!(rows.iter().flat_map(|row| &row.spans).any(|span| {
            span.content == "Bold" && span.style.add_modifier.contains(super::Modifier::BOLD)
        }));

        let narrow = super::wrap_transcript("Krabb\n**Bold**", "Krabb", 4);

        assert!(narrow.iter().all(|row| row.width() <= 4));

        assert!(narrow.iter().flat_map(|row| &row.spans).any(|span| {
            span.content == "Bold" && span.style.add_modifier.contains(super::Modifier::BOLD)
        }));

        let empty_code = super::wrap_transcript("Krabb\n```rust", "Krabb", 40);

        assert!(rendered(&empty_code).contains("┌─ rust"));
    }

    #[test]
    fn fenced_code_blocks_show_a_language_panel_and_preserve_code_lines() {
        let transcript = concat!(
            "Krabb\nBefore the example.\n```js\n",
            "const speaker = \"System\";\nSystem\n",
            "const answer = 42;\n```\nAfter the example."
        );

        let (rows, message_ranges) = super::wrap_transcript_layout(transcript, "Krabb", 60);
        let rows = rows.lines;

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let rendered = rows.iter().map(row_text).collect::<Vec<_>>();

        assert_eq!(message_ranges.len(), 1);
        assert!(rendered.iter().any(|row| row.starts_with("▌ ┌─ js ─")));
        assert!(rendered.iter().any(|row| row.contains("const speaker = \"System\";")));
        assert!(rendered.iter().any(|row| row.contains("▌ │ System")));
        assert!(rendered.iter().any(|row| row.contains("const answer = 42;")));
        assert!(rendered.iter().any(|row| row.contains("After the example.")));
        assert!(!rendered.iter().any(|row| row.contains("```")));

        let code_row = rows.iter().find(|row| row_text(row).contains("const answer")).unwrap();

        assert!(code_row.spans.iter().all(|span| span.style.bg.is_none()));

        let header_row = rows.iter().find(|row| row_text(row).contains("┌─ js ")).unwrap();

        assert!(header_row.spans.iter().all(|span| span.style.bg.is_none()));
        assert!(header_row.spans.iter().all(|span| span.style.fg == Some(super::ACCENT_COLOR)));
    }

    #[test]
    fn code_panels_render_open_streams_and_wrap_long_unicode_lines() {
        let transcript = "Krabb\n```rust\nlet greeting = \"こんにちは世界\";";
        let rows = super::wrap_transcript(transcript, "Krabb", 28);

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let rendered = rows.iter().map(row_text).collect::<Vec<_>>();

        let code = rows
            .iter()
            .flat_map(|row| &row.spans)
            .filter(|span| {
                let border = ['│', '▌', '┌', '└'].iter().any(|edge| span.content.contains(*edge));

                !span.content.trim().is_empty() && !border
            })
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert!(rendered.iter().any(|row| row.starts_with("▌ ┌─ rust")));
        assert!(code.contains("こんにちは世界"));
        assert!(rendered.iter().any(|row| row.starts_with("▌ └")));
        assert!(rendered.iter().all(|row| UnicodeWidthStr::width(row.as_str()) <= 28));
    }

    #[test]
    fn code_fence_parser_supports_tildes_and_sanitizes_the_language_label() {
        assert_eq!(
            super::opening_code_fence("  ~~~~ c++ title=sample"),
            Some(('~', 4, "c++".into()))
        );

        assert_eq!(super::opening_code_fence("```"), Some(('`', 3, "code".into())));
        assert!(super::opening_code_fence("    ```js").is_none());
        assert!(!super::is_closing_code_fence("  ```", '~', 3));
        assert!(super::is_closing_code_fence("  ~~~~  ", '~', 3));
        assert!(!super::is_closing_code_fence("~~~ trailing", '~', 3));
    }

    #[test]
    fn timestamped_message_boundaries_recover_after_an_unclosed_code_fence() {
        let transcript = concat!(
            "Krabb | 2026-10-03 at 12:00\n```js\n",
            "const title = \"System\";\n",
            "You | 2026-10-03 at 12:01\nNext turn."
        );

        let (_, message_ranges) = super::wrap_transcript_layout(transcript, "Krabb", 60);

        assert_eq!(message_ranges.len(), 2);
    }

    #[test]
    fn message_timestamps_appear_only_on_the_hovered_message() {
        let transcript = "You | 2026-10-01 at 12:26\nping\n\nKrabb | 2026-10-01 at 12:27\npong";

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let rows = super::wrap_transcript_layout(transcript, "Krabb", 80).0.lines;
        let visible = rows.iter().map(row_text).collect::<String>();

        assert!(visible.contains("You"));
        assert!(visible.contains("Krabb"));
        assert!(!visible.contains("2026-10-01"));

        let hovered = hover_rows(transcript, 80, 1);
        let hovered = hovered.iter().map(row_text).collect::<String>();

        assert!(!hovered.contains("You, 2026-10-01"));
        assert!(hovered.contains("Krabb, 2026-10-01 at 12:27"));

        let header = hover_rows(transcript, 80, 1)
            .into_iter()
            .find(|row| row.spans.iter().any(|span| span.content == "Krabb"))
            .unwrap();

        let actor = header.spans.iter().find(|span| span.content == "Krabb").unwrap();

        let timestamp =
            header.spans.iter().find(|span| span.content.starts_with(", 2026-10-01")).unwrap();

        assert_eq!(actor.style.fg, Some(super::ACCENT_COLOR));
        assert!(actor.style.add_modifier.contains(super::Modifier::BOLD | super::Modifier::ITALIC));
        assert_eq!(timestamp.style.fg, Some(Color::DarkGray));
        assert!(timestamp.style.add_modifier.contains(super::Modifier::ITALIC));
        assert!(!timestamp.style.add_modifier.contains(super::Modifier::BOLD));
    }

    #[test]
    fn hover_coordinates_map_to_visible_message_rows_only() {
        let area = Rect::new(5, 3, 40, 8);
        let message_rows = [2..5, 7..9];

        assert_eq!(super::hovered_message_at(Some((6, 3)), area, 2, &message_rows), Some(0));
        assert_eq!(super::hovered_message_at(Some((6, 8)), area, 2, &message_rows), Some(1));
        assert_eq!(super::hovered_message_at(Some((6, 6)), area, 2, &message_rows), None);
        assert_eq!(super::hovered_message_at(Some((50, 3)), area, 2, &message_rows), None);
        assert_eq!(super::hovered_message_at(None, area, 2, &message_rows), None);
    }

    #[tokio::test]
    async fn moving_the_mouse_over_and_away_from_a_message_toggles_its_timestamp() {
        let (mut command_tx, _) = duplex(1024);

        let mut app = App {
            transcript: "Krabb | 2026-10-01 at 12:27\npong".into(),
            name: "Krabb".into(),
            ..App::default()
        };

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("Krabb, 2026-10-01 at 12:27"));

        let input_area = app.input_area.unwrap();

        handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: input_area.x,
                row: input_area.y,
                modifiers: KeyModifiers::NONE,
            }),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("Krabb"));
        assert!(!rendered.contains("2026-10-01"));
    }

    #[test]
    fn monochrome_transcript_clears_foreground_and_background_colors() {
        let mut rows = super::wrap_transcript("You\nhello", "Krabb", 40);

        super::strip_transcript_colors(&mut rows);

        assert!(rows.iter().flat_map(|row| &row.spans).all(|span| {
            span.style.fg.is_none()
                && span.style.bg.is_none()
                && span.style.underline_color.is_none()
        }));
    }

    #[test]
    fn monochrome_frame_preserves_help_without_emitting_colors() {
        let mut app = App { theme_enabled: false, ..App::default() };

        app.push_bot("Commands:\n  /history help  Show this help.\n".into());

        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let buffer = terminal.backend().buffer();
        let rendered = buffer.content().iter().map(|cell| cell.symbol()).collect::<String>();

        assert!(rendered.contains("Commands:"));
        assert!(rendered.contains("/history help"));

        assert!(buffer.content().iter().all(|cell| {
            cell.fg == Color::Reset
                && cell.bg == Color::Reset
                && cell.underline_color == Color::Reset
        }));
    }

    #[test]
    fn tree_lines_with_wide_characters_never_split_a_character() {
        for line in ["   ├─ tools@v0.1.0-rc.7  installed", "   └─ x", "  é", "   ├"] {
            if let Some((command, description)) = super::help_command_segments(line) {
                assert_eq!(format!("{command}{description}"), line);
            }
        }

        let (command, description) =
            super::help_command_segments("   ├─ tools  Runs shell commands.").unwrap();

        assert_eq!(command, "   ├─ tools");
        assert_eq!(description, "  Runs shell commands.");
    }

    #[test]
    fn wrapped_help_descriptions_hang_indent_under_the_description_column() {
        let line = "  /workspace [path|reset]  Show or change this session's filesystem root.";
        let (command, description) = super::help_command_segments(line).unwrap();
        let rows = super::wrap_help_command(command, description, 40).lines;

        let indent = UnicodeWidthStr::width(command)
            + description.chars().take_while(|character| character.is_whitespace()).count();

        let continuation = rows.get(1).unwrap();

        let continuation_text =
            continuation.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert_eq!(
            continuation_text.chars().take_while(|character| *character == ' ').count(),
            indent
        );
    }

    #[test]
    fn transcript_wraps_at_word_boundaries_and_hides_soft_wrap_spaces() {
        let rows = super::wrap_transcript_line("alpha workspace beta", "Krabb", 9).lines;

        let row_text =
            |row: &Line<'_>| row.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        let rendered = rows.iter().map(row_text).collect::<Vec<_>>();

        assert_eq!(rendered, ["alpha", "workspace", "beta"]);
        assert!(rendered.iter().all(|row| !row.starts_with(' ')));
    }

    #[test]
    fn exit_feedback_is_visible_during_shutdown() {
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        let mut app = App { exiting: true, ..App::default() };

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("Exiting Krabb…"));
    }

    #[test]
    fn transcript_rails_continue_across_message_paragraphs() {
        let rows = super::wrap_transcript(
            "You | now\nFirst paragraph.\n\nSecond paragraph.\n\nKrabb | now\nReply.",
            "Krabb",
            60,
        );

        let second_paragraph = rows
            .iter()
            .position(|row| row.spans.iter().any(|span| span.content == "Second paragraph."));

        let paragraph_gap = second_paragraph.unwrap().saturating_sub(1);

        assert!(rows[paragraph_gap].spans.iter().any(|span| span.content == "▌ "));
    }

    #[test]
    fn labels_saved_messages_with_their_recorded_times_and_role_rails() {
        let messages = [
            krabb_core::types::Message {
                id: "tui-user-1709164800000-1".into(),
                session: "work".into(),
                role: krabb_core::types::Role::User,
                sender: None,
                content: vec![krabb_core::types::Content::Text { text: "List files".into() }],
            },
            krabb_core::types::Message {
                id: "tui-assistant-1709164860000-1".into(),
                session: "work".into(),
                role: krabb_core::types::Role::Assistant,
                sender: None,
                content: vec![krabb_core::types::Content::Text { text: "Done.".into() }],
            },
        ];

        let transcript = super::render_messages(&messages, "Krabb");

        let user_time = crate::date::format_datetime(1_709_164_800).unwrap();
        let assistant_time = crate::date::format_datetime(1_709_164_860).unwrap();

        assert!(transcript.contains(&format!("You | {user_time}\nList files")));
        assert!(transcript.contains(&format!("Krabb | {assistant_time}\nDone.")));

        let rows = super::wrap_transcript(&transcript, "Krabb", 50);

        assert!(rows.iter().any(|row| row.spans.iter().any(|span| span.content == "▌ ")));
        assert!(rows.iter().any(|row| row.spans.iter().any(|span| span.content == "▌ ")));
    }

    #[test]
    fn elapsed_generation_time_is_compact_and_human_readable() {
        assert_eq!(super::format_elapsed(std::time::Duration::from_secs(9)), "9s");
        assert_eq!(super::format_elapsed(std::time::Duration::from_secs(62)), "1m 02s");
    }

    #[test]
    fn notice_and_key_hint_use_the_default_foreground() {
        for text in [
            "No intelligence plugin is installed. Install a model plugin to send messages.",
            "Use Ctrl+O for a new message line.",
        ] {
            let row = super::wrap_transcript_line(text, "Krabb", 100).lines;

            assert_eq!(row[0].spans[0].style.fg, None);
        }
    }

    #[test]
    fn list_items_keep_regular_transcript_styling() {
        for line in [
            "- Enter `q` to quit.",
            "– Other input is ignored.",
            "* A regular list item.",
            "o Another regular list item.",
        ] {
            let row = super::wrap_transcript_line(line, "Krabb", 100).lines;

            assert_eq!(row.len(), 1);
            assert_eq!(row[0].spans.len(), 1);
            assert_eq!(row[0].spans[0].content, line);
            assert_eq!(row[0].spans[0].style, super::Style::default());
        }
    }

    #[test]
    fn help_commands_and_descriptions_use_distinct_colors() {
        let row = super::wrap_transcript_line(
            "  /statusline [reset]   Choose which details appear in the bottom statusline.",
            "Krabb",
            100,
        )
        .lines;

        assert!(
            row[0]
                .spans
                .iter()
                .any(|span| { span.content.contains("/statusline") && span.style.fg.is_none() })
        );

        let rendered = row[0].spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert!(rendered.contains("Choose which details"));
        assert!(row[0].spans.iter().skip(1).all(|span| span.style.fg == Some(Color::DarkGray)));

        let row = super::wrap_transcript_line(
            "  /schedule add <timing> <text> Manage the selected model.",
            "Krabb",
            100,
        )
        .lines;

        assert!(row[0].spans.iter().any(|span| {
            span.content.contains("/schedule add <timing> <text>") && span.style.fg.is_none()
        }));

        let rendered = row[0].spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert!(rendered.contains("Manage the selected model"));
        assert!(row[0].spans.iter().skip(1).all(|span| span.style.fg == Some(Color::DarkGray)));

        let row =
            super::wrap_transcript_line("  !<command>  Run a shell command directly.", "Krabb", 80)
                .lines;

        assert!(
            row[0]
                .spans
                .iter()
                .any(|span| { span.content.contains("!<command>") && span.style.fg.is_none() })
        );

        assert!(row[0].spans.iter().skip(1).all(|span| span.style.fg == Some(Color::DarkGray)));
    }

    #[test]
    fn migrates_legacy_statusline_placeholders_to_fixed_options() {
        let options = super::statusline_from_legacy("{name} / {session}");

        assert!(options.title);
        assert!(options.session);
        assert!(!options.model);
        assert!(!options.context);
        assert!(!options.workspace);
        assert!(!options.status);

        assert_eq!(super::statusline_from_legacy("old custom text"), StatuslineOptions::default());
    }

    #[test]
    fn statusline_shows_workspace_label_and_only_its_basename() {
        let app = App {
            name: "Krabb".into(),
            model: "unset".into(),
            session: "default".into(),
            workspace: "/home/airscript/repos/personal/krabb".into(),
            context_usage: Some(krabb_core::types::ContextUsage { used: 12345, limit: 128000 }),
            statusline: StatuslineOptions::default(),
            ..App::default()
        };

        assert_eq!(
            render_statusline(&app),
            "Krabb | model: unset | context: 12,345/128,000 (9.6%) | session: default | workspace: krabb"
        );
    }

    #[test]
    fn statusline_reports_unavailable_context_for_providers_without_usage() {
        let app = App {
            statusline: StatuslineOptions {
                title: false,
                model: false,
                context: true,
                session: false,
                workspace: false,
                status: false,
            },
            ..App::default()
        };

        assert_eq!(render_statusline(&app), "context: unavailable");
    }

    #[test]
    fn restores_session_context_with_the_correct_model_label() {
        let mut app = App {
            name: "Ada".into(),
            session: "old".into(),
            model: "old-model".into(),
            statusline: StatuslineOptions {
                title: true,
                model: true,
                context: false,
                session: true,
                workspace: false,
                status: false,
            },

            model_available: false,
            ..App::default()
        };

        app.transcript_scroll.set_extent(30, 10);
        app.transcript_scroll.scroll_up(12);

        app.restore_session(super::SessionView {
            id: "fresh".into(),
            model: crate::DEFAULT_MODEL.into(),
            workspace: Some("/work".into()),
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert_eq!(app.session, "fresh");
        assert_eq!(app.model, "unset");
        assert_eq!(app.workspace, "/work");
        assert!(app.transcript_scroll.follow_end);
        assert_eq!(render_statusline(&app), "Ada | model: unset | session: fresh");

        app.model_available = true;

        app.restore_session(super::SessionView {
            id: "configured".into(),
            model: "provider/model".into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert_eq!(app.model, "provider/model");
        assert!(app.workspace.is_empty());
        assert_eq!(render_statusline(&app), "Ada | model: provider/model | session: configured");
    }

    #[test]
    fn refreshes_a_shared_session_snapshot_without_requiring_a_manual_reload() {
        let mut app = App {
            name: "Krabb".into(),
            session: "shared".into(),
            model: "model".into(),
            default_workspace: "/work".into(),
            ..App::default()
        };

        app.refresh_session(super::SessionView {
            id: "shared".into(),
            model: "model".into(),
            workspace: Some("/work".into()),
            context_usage: None,
            messages: vec![krabb_core::types::Message {
                id: "new-user-message".into(),
                session: "shared".into(),
                role: krabb_core::types::Role::User,
                sender: Some("tui".into()),
                content: vec![krabb_core::types::Content::Text {
                    text: "message from the other TUI".into(),
                }],
            }],
            working: true,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains("message from the other TUI"));
        assert!(app.session_working);
    }

    #[test]
    fn compaction_snapshot_waits_for_the_local_system_reply_to_be_saved() {
        let mut app = App {
            name: "Krabb".into(),
            session: "work".into(),
            model: "model".into(),
            ..App::default()
        };

        app.begin_interaction("/compact");
        app.push_user("/compact");
        app.reply_pending = true;
        app.reply_system = true;

        app.refresh_session(super::SessionView {
            id: "work".into(),
            model: "model".into(),
            workspace: None,
            context_usage: None,
            messages: vec![krabb_core::types::Message {
                id: "compact-summary".into(),
                session: "work".into(),
                role: krabb_core::types::Role::Assistant,
                sender: Some("compaction".into()),
                content: vec![krabb_core::types::Content::Text {
                    text: "Earlier conversation summary: Keep the project goals.".into(),
                }],
            }],
            working: false,
            queue: Vec::new(),
        });

        assert!(app.transcript.contains("/compact"));
        assert!(!app.transcript.contains("Earlier conversation summary"));

        let reply = "Compacted 11 older messages into a summary; kept 5 recent messages.";
        let completed = app.push_assistant_output(format!("{reply}\n> "));

        assert_eq!(completed.len(), 1);

        app.refresh_session(super::SessionView {
            id: "work".into(),
            model: "model".into(),
            workspace: None,
            context_usage: None,
            messages: vec![
                krabb_core::types::Message {
                    id: "tui-interaction-user-1709164800000-1".into(),
                    session: "work".into(),
                    role: krabb_core::types::Role::User,
                    sender: Some("tui".into()),
                    content: vec![krabb_core::types::Content::Text { text: "/compact".into() }],
                },
                krabb_core::types::Message {
                    id: "tui-system-interaction-assistant-1709164860000-1".into(),
                    session: "work".into(),
                    role: krabb_core::types::Role::Assistant,
                    sender: None,
                    content: vec![krabb_core::types::Content::Text { text: reply.into() }],
                },
            ],
            working: false,
            queue: Vec::new(),
        });

        assert_eq!(app.transcript.matches(reply).count(), 1);
        assert!(app.transcript.contains("System | "));
    }

    #[test]
    fn shared_session_refresh_does_not_replace_an_animating_local_reply() {
        let mut app = App {
            name: "Krabb".into(),
            session: "shared".into(),
            model: "model".into(),
            typewriter: true,
            reply_pending: true,
            reply_system: true,
            ..App::default()
        };

        let reply = "Commands:\n  /status  Show runtime status.\n";

        app.begin_interaction("/help");
        app.push_user("/help");

        let completed = app.push_assistant_output(format!("{reply}> "));

        assert_eq!(completed.len(), 1);
        assert!(app.transcript.contains("System | "));

        for _ in 0..4 {
            app.reveal_next();

            let transcript = app.transcript.clone();
            let queued = app.reveal_queue.len();

            app.refresh_session(super::SessionView {
                id: "shared".into(),
                model: "model".into(),
                workspace: None,
                context_usage: None,
                messages: Vec::new(),
                working: false,
                queue: Vec::new(),
            });

            assert_eq!(app.transcript, transcript);
            assert_eq!(app.reveal_queue.len(), queued);
        }

        app.reveal_all();

        assert!(app.transcript.contains("Commands:"));
        assert!(app.transcript.contains("Show runtime status."));
    }

    #[test]
    fn separates_live_replies_once_after_session_restore_and_on_empty_session() {
        let mut app = App { name: "Krabb".into(), ..App::default() };

        app.push_bot("Created session temp.\n".into());

        assert!(app.transcript.starts_with("Krabb | "));
        assert!(app.transcript.ends_with("\nCreated session temp.\n"));

        app.restore_session(super::SessionView {
            id: "work".into(),
            model: "model".into(),
            workspace: None,
            context_usage: None,
            messages: vec![krabb_core::types::Message {
                id: "old-reply".into(),
                session: "work".into(),
                role: krabb_core::types::Role::Assistant,
                sender: None,
                content: vec![krabb_core::types::Content::Text { text: "Previous reply".into() }],
            }],
            working: false,
            queue: Vec::new(),
        });

        app.push_bot("Using session work.\n".into());

        assert!(app.transcript.contains("Krabb\nPrevious reply"));
        assert!(app.transcript.ends_with("Using session work.\n"));

        assert!(
            super::wrap_transcript(&app.transcript, "Krabb", 80)
                .iter()
                .any(|row| row.spans.iter().any(|span| span.content == "▌ "))
        );
    }

    #[test]
    fn renders_an_unboxed_conversation_and_horizontal_prompt() {
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        let mut app = App {
            transcript: "Welcome\nAnswer".into(),
            input: "next".chars().collect(),
            cursor: 4,
            status: "Local session".into(),
            session: "main".into(),
            ..App::default()
        };

        app.name = "Krabb".into();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(!rendered.contains("Conversation"));
        assert!(!rendered.contains("Agent"));
        assert!(rendered.contains("Welcome"));
        assert!(rendered.contains("Message"));
        assert!(rendered.contains("▌ next"));
        assert!(rendered.contains("Esc Quit ─"));

        let buffer = terminal.backend().buffer();
        let input_area = app.input_area.unwrap();
        let gap_row = input_area.y - super::COMPOSER_GAP_ROWS;

        assert_eq!(buffer[(input_area.x + 2, input_area.y)].symbol(), "M");
        assert!((0..buffer.area.width).all(|x| buffer[(x, gap_row)].symbol() == " "));

        assert!(
            (input_area.x..input_area.x + input_area.width)
                .any(|x| buffer[(x, input_area.y)].symbol() == "─")
        );

        assert_eq!(buffer[(input_area.x, input_area.y + input_area.height - 1)].symbol(), "─");

        assert!((input_area.y..input_area.y + input_area.height).all(|y| {
            buffer[(input_area.x, y)].symbol() != "│"
                && buffer[(input_area.x + input_area.width - 1, y)].symbol() != "│"
        }));

        assert!(rendered.contains(" | Krabb | /help for commands"));

        assert!(!rendered.contains("Ready | /help for commands"));

        app.push_output("Again".into());
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        assert!(app.transcript.ends_with("Again"));

        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("Again")
        );
    }

    #[test]
    fn explains_when_a_session_has_no_saved_messages() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut app = App::default();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("No messages in this session yet."));
    }

    #[tokio::test]
    async fn persists_command_and_no_model_interactions_for_session_restore() {
        let root =
            std::env::temp_dir().join(format!("krabb-tui-interactions-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);
        let home = root.to_string_lossy().into_owned();

        crate::local_aware(
            home.clone(),
            "session.ensure".into(),
            serde_json::json!({"id": "tui-work", "model": "model-work"}),
        )
        .await
        .unwrap();

        let mut app = App { session: "tui-work".into(), model_available: false, ..App::default() };

        app.begin_interaction("/status");

        assert!(app.capture_interaction_output("Runtime: ").is_empty());
        assert!(app.capture_interaction_output("stopped.\n").is_empty());

        let mut saved = app.capture_interaction_output("> ").pop().unwrap();

        super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

        app.begin_interaction("hello without a model");

        let mut saved = app
            .capture_interaction_output(
                "No intelligence plugin is installed. Install a model plugin to send messages; session and help commands remain available.\n> ",
            )
            .pop()
            .unwrap();

        super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

        app.begin_interaction("/session missing");
        app.capture_interaction_output("\nSession was not found.");

        let mut saved = app.finish_interactions().pop().unwrap();

        super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

        let session = super::load_session(&home, "tui-work", crate::local_aware).await.unwrap();
        let transcript = super::render_messages(&session.messages, "Krabb");

        assert_eq!(session.messages.len(), 6);
        assert!(transcript.contains("You | "));
        assert!(transcript.contains("System | "));
        assert!(transcript.contains("/status"));
        assert!(transcript.contains("Runtime: stopped."));
        assert!(transcript.contains("hello without a model"));
        assert!(transcript.contains("No intelligence plugin is installed."));
        assert!(transcript.contains("/session missing"));
        assert!(transcript.contains("Session was not found."));
        assert!(!transcript.contains("Error:"));

        let bounded =
            super::bounded_interaction_text(&format!("{}é", "x".repeat(super::INTERACTION_LIMIT)));

        assert!(bounded.len() <= super::INTERACTION_LIMIT);
        assert!(bounded.ends_with("[history entry truncated]"));

        app.begin_interaction("/session rename old-name");

        let saved = app
            .capture_interaction_output("Renamed session old-name to new-name.\n> ")
            .pop()
            .unwrap();

        assert_eq!(saved.session, "new-name");

        app.begin_interaction("/first");
        app.begin_interaction("/second");

        let saved = app.capture_interaction_output("first reply\n> second reply\n> ");

        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].output, "first reply");
        assert_eq!(saved[1].output, "second reply");

        app.begin_interaction("/large");

        let saved = app
            .capture_interaction_output(&format!(
                "{}\n> ",
                "x".repeat(super::INTERACTION_LIMIT + 10)
            ))
            .pop()
            .unwrap();

        assert!(saved.output.ends_with("[history entry truncated]"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn active_turn_accepts_chat_and_shows_command_reply_as_system() {
        let (mut command_tx, mut command_rx) = duplex(1024);
        let mut app = App { generation_active: true, ..App::default() };

        app.input = "please wait".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(app.input.is_empty());
        assert!(!app.transcript.contains("please wait"));

        let mut queued = [0; 64];
        let count = command_rx.read(&mut queued).await.unwrap();

        assert_eq!(&queued[..count], b"\"please wait\"\n");
        assert!(app.pending_interactions.is_empty());

        app.input.clear();
        app.cursor = 0;

        for character in "/approvals".chars() {
            handle_event(
                Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
                &mut app,
                &mut command_tx,
                false,
            )
            .await
            .unwrap();
        }

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let mut submitted = [0; 32];
        let count = command_rx.read(&mut submitted).await.unwrap();

        assert_eq!(&submitted[..count], b"\"/approvals\"\n");
        assert!(app.transcript.contains("You | "));
        assert!(!app.transcript.contains("System | "));

        app.push_system("Pending approvals: none.");

        assert!(app.transcript.contains("System | "));
    }

    #[tokio::test]
    async fn shared_working_session_submits_chat_for_durable_admission() {
        let (mut command_tx, mut command_rx) = duplex(1024);
        let mut app = App { session_working: true, ..App::default() };

        app.input = "hello from the second TUI".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(app.input.is_empty());
        assert!(!app.transcript.contains("You | "));
        assert!(app.pending_interactions.is_empty());

        let mut queued = [0; 128];
        let count = command_rx.read(&mut queued).await.unwrap();

        assert_eq!(&queued[..count], b"\"hello from the second TUI\"\n");
    }

    #[test]
    fn system_rail_uses_the_statusline_gray() {
        let rows = super::wrap_transcript("System | now\nApproval needed.", "Krabb", 60);
        let title = rows[0].spans.iter().find(|span| span.content == "System").unwrap();
        let rail = rows[0].spans.iter().find(|span| span.content == "▌ ").unwrap();

        assert_eq!(title.style.fg, Some(Color::DarkGray));
        assert_eq!(rail.style.fg, Some(Color::DarkGray));
    }

    #[test]
    fn approval_actions_and_command_are_highlighted() {
        for line in [
            "Tool: shell",
            "Arguments: {\"command\":\"rm foo\"}",
            "Command: rm foo",
            "Approve: /approve id",
            "Deny: /deny id",
        ] {
            let row = super::wrap_transcript_line(line, "Krabb", 80).lines;

            assert_eq!(row[0].spans.len(), 2);
            assert_eq!(row[0].spans[0].style.fg, Some(Color::DarkGray));
            assert!(row[0].spans[1].style.add_modifier.contains(ratatui::style::Modifier::BOLD));

            let expected = super::ACCENT_COLOR;

            assert_eq!(row[0].spans[1].style.fg, Some(expected));
        }
    }

    #[test]
    fn tree_listings_use_branch_connectors_instead_of_status_glyphs() {
        let entry = super::super::format_tree_entry(
            "codex | v1.0.0",
            &["health: ready".into(), "permissions: none".into()],
            false,
        );

        assert_eq!(entry, "├─ codex | v1.0.0\n│  ├─ health: ready\n│  └─ permissions: none");
        assert!(!entry.contains('◆'));
        assert!(!entry.contains('◇'));
    }

    #[test]
    fn coalesces_keys_that_arrive_together_into_a_paste() {
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));

        let release = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        ));

        let pasted = super::coalesce(vec![
            key(KeyCode::Char('C')),
            release.clone(),
            key(KeyCode::Char(':')),
            key(KeyCode::Enter),
            key(KeyCode::Char('x')),
        ]);

        assert_eq!(pasted, vec![Event::Paste("C:\nx".into())]);

        let typed = super::coalesce(vec![key(KeyCode::Char('a'))]);

        assert_eq!(typed, vec![key(KeyCode::Char('a'))]);

        let control = Event::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));

        let mixed = super::coalesce(vec![
            key(KeyCode::Char('h')),
            key(KeyCode::Char('i')),
            control.clone(),
            key(KeyCode::Enter),
        ]);

        assert_eq!(mixed, vec![Event::Paste("hi".into()), control, key(KeyCode::Enter)]);

        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;

        let path = super::coalesce(vec![
            key(KeyCode::Char('C')),
            key(KeyCode::Char(':')),
            Event::Key(KeyEvent::new(KeyCode::Char('\\'), altgr)),
            key(KeyCode::Char('a')),
        ]);

        assert_eq!(path, vec![Event::Paste("C:\\a".into())]);
    }

    #[tokio::test]
    async fn attaches_pasted_files_and_sends_them_with_the_message() {
        let root = std::env::temp_dir().join(format!("krabb-tui-attach-{}", std::process::id()));
        let shot = root.join("shot.png");

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&shot, b"png").unwrap();

        let (mut command_tx, mut command_rx) = duplex(4096);
        let mut app = App { model_available: true, ..App::default() };

        handle_event(Event::Paste("hello\r\nworld".into()), &mut app, &mut command_tx, false)
            .await
            .unwrap();

        assert_eq!(app.input.iter().collect::<String>(), "hello\nworld");
        assert!(app.attachments.is_empty());

        app.input.clear();
        app.cursor = 0;

        let pasted = format!("'{}'", shot.display());

        handle_event(Event::Paste(pasted.clone()), &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.attachments.len(), 1);
        assert_eq!(app.input.iter().collect::<String>(), "[Image #1] ");
        assert_eq!(app.status, "Attached shot.png as [Image #1].");

        let backspace = Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));

        handle_event(backspace.clone(), &mut app, &mut command_tx, false).await.unwrap();
        handle_event(backspace, &mut app, &mut command_tx, false).await.unwrap();

        assert!(app.input.is_empty());
        assert!(app.attachments.is_empty());
        assert!(shot.exists());

        app.input = "look at".chars().collect();
        app.cursor = app.input.len();

        handle_event(Event::Paste(pasted.clone()), &mut app, &mut command_tx, false).await.unwrap();

        handle_event(Event::Paste(pasted), &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.input.iter().collect::<String>(), "look at [Image #2] [Image #3] ");

        // A label deleted by hand leaves its attachment out of the message.
        app.input = "look at [Image #3] ".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        drop(command_tx);

        let mut sent = String::new();

        command_rx.read_to_string(&mut sent).await.unwrap();

        let (text, attachments) = crate::attachments::decode(sent.trim()).unwrap();

        assert_eq!(text, "look at [Image #3] ");
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].path, shot);
        assert_eq!(attachments[0].label, "[Image #3]");
        assert!(app.attachments.is_empty());
        assert!(app.transcript.contains("look at [Image #3]"));

        let (mut command_tx, _command_rx) = duplex(4096);
        let mut app = App { model_available: true, ..App::default() };

        app.input = format!("/attach {}", shot.display()).chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.attachments.len(), 1);
        assert!(app.transcript.contains("Attached shot.png as [Image #1]."));

        app.session_working = true;
        app.input = "describe [Image #1]".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.attachments.len(), 1);
        assert_eq!(app.input.iter().collect::<String>(), "describe [Image #1]");
        assert!(app.status.starts_with("Krabb is busy, so send the attachments"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn backspace_removes_a_placeholder_inside_the_text_with_its_attachment() {
        let mut app = App { input: "see ".chars().collect(), cursor: 4, ..App::default() };

        let attachment = |name: &str| crate::attachments::Attachment {
            path: format!("/missing/{name}").into(),
            name: name.into(),
            temporary: false,
            label: String::new(),
        };

        app.attachments = vec![attachment("a.png").labelled(1), attachment("b.pdf").labelled(2)];
        app.input = "see [Image #1] and [File #2] now".chars().collect();
        app.cursor = "see [Image #1]".chars().count();

        assert!(app.remove_label());
        assert_eq!(app.input.iter().collect::<String>(), "see  and [File #2] now");
        assert_eq!(app.cursor, 4);
        assert_eq!(app.attachments.len(), 1);
        assert_eq!(app.attachments[0].label, "[File #2]");
        assert!(!app.remove_label());
    }

    #[tokio::test]
    async fn attachments_number_through_the_conversation_and_follow_their_labels() {
        let root = std::env::temp_dir().join(format!("krabb-tui-labels-{}", std::process::id()));
        let shot = root.join("shot.png");

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&shot, b"png").unwrap();

        let (mut command_tx, _command_rx) = duplex(4096);
        let mut app = App { model_available: true, ..App::default() };

        app.transcript = "You\nWho is [Image #3]?\n\n".into();

        let enter = || Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        let attach = |app: &mut App| {
            app.input = format!("/attach {}", shot.display()).chars().collect();
            app.cursor = app.input.len();
        };

        attach(&mut app);
        handle_event(enter(), &mut app, &mut command_tx, false).await.unwrap();
        attach(&mut app);
        handle_event(enter(), &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.input.iter().collect::<String>(), "[Image #4] [Image #5] ");
        assert_eq!(app.attachments.len(), 2);

        // An action runs as a command yet keeps the draft and what it attaches.
        super::run_action("/help", &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.attachments.len(), 2);

        // A label deleted by hand frees its attachment at the next attach.
        app.input = "[Image #5] ".chars().collect();
        app.cursor = app.input.len();

        app.attach(vec![crate::attachments::Attachment {
            path: shot.clone(),
            name: "again.png".into(),
            temporary: false,
            label: String::new(),
        }]);

        let labels = app.attachments.iter().map(|item| item.label.as_str()).collect::<Vec<_>>();

        assert_eq!(labels, ["[Image #5]", "[Image #6]"]);
        assert_eq!(crate::attachments::highest("[File #2] [Audio #7] [Image #x]"), 7);
        assert_eq!(crate::attachments::highest("[Image #18446744073709551615]"), 0);

        // A trimmed transcript no longer shows earlier labels, yet numbers keep counting.
        app.transcript.clear();
        app.input.clear();
        app.cursor = 0;

        app.attach(vec![crate::attachments::Attachment {
            path: shot.clone(),
            name: "later.png".into(),
            temporary: false,
            label: String::new(),
        }]);

        assert_eq!(app.attachments.last().unwrap().label, "[Image #7]");

        // Another session counts its own attachments from #1, and the first keeps its count.
        let first = app.session.clone();

        app.session = "other".into();
        app.input.clear();
        app.cursor = 0;

        app.attach(vec![crate::attachments::Attachment {
            path: shot.clone(),
            name: "elsewhere.png".into(),
            temporary: false,
            label: String::new(),
        }]);

        assert_eq!(app.attachments.last().unwrap().label, "[Image #1]");

        app.session = first;
        app.input.clear();
        app.cursor = 0;

        app.attach(vec![crate::attachments::Attachment {
            path: shot.clone(),
            name: "back.png".into(),
            temporary: false,
            label: String::new(),
        }]);

        assert_eq!(app.attachments.last().unwrap().label, "[Image #8]");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_session_continues_its_saved_numbers_and_starts_over_when_cleared() {
        let root = std::env::temp_dir().join(format!("krabb-tui-numbers-{}", std::process::id()));
        let shot = root.join("shot.png");

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&shot, b"png").unwrap();

        let attach = |app: &mut App, name: &str| {
            app.input.clear();
            app.cursor = 0;

            app.attach(vec![crate::attachments::Attachment {
                path: shot.clone(),
                name: name.into(),
                temporary: false,
                label: String::new(),
            }]);

            app.attachments.last().unwrap().label.clone()
        };

        let mut app = App::default();

        app.restore_session(super::SessionView {
            id: "saved".into(),
            model: crate::DEFAULT_MODEL.into(),
            workspace: None,
            context_usage: None,
            messages: vec![krabb_core::types::Message {
                id: "earlier".into(),
                session: "saved".into(),
                role: krabb_core::types::Role::User,
                sender: Some("tui".into()),
                content: vec![krabb_core::types::Content::Text {
                    text: "compare [Image #4]".into(),
                }],
            }],
            working: false,
            queue: Vec::new(),
        });

        // The saved history set the count, so trimming the transcript does not reuse #4.
        app.transcript.clear();

        assert_eq!(attach(&mut app, "next.png"), "[Image #5]");

        // A rename keeps the count, so the trimmed numbers are still not reused.
        app.begin_interaction("/session rename renamed");

        app.apply_session(super::SessionView {
            id: "renamed".into(),
            model: crate::DEFAULT_MODEL.into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        app.transcript.clear();

        assert_eq!(app.session, "renamed");
        assert_eq!(attach(&mut app, "renamed.png"), "[Image #6]");

        app.pending_clear = true;
        app.observe_context_output("Conversation cleared.\n> ");

        assert_eq!(attach(&mut app, "fresh.png"), "[Image #1]");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_shows_named_attachments_where_the_text_placed_them() {
        use krabb_core::types::Content;

        let image =
            |name: &str| Content::Image { uri: "file:///x.png".into(), alt: Some(name.into()) };

        let content = vec![
            Content::Text { text: "Who is [Image #1]?".into() },
            Content::Text { text: "[Image #1]".into() },
            image("clipboard-1.png"),
            Content::Text { text: "[Image #2]".into() },
            image("clipboard-2.png"),
        ];

        assert_eq!(
            super::message_body(&content),
            "Who is [Image #1]?\n[Image #2]\n[Image: clipboard-2.png]"
        );

        assert_eq!(super::message_body(&[image("old.png")]), "[Image: old.png]");
        assert!(!super::is_label("[Image #x]"));
        assert!(!super::is_label("[Photo #1]"));
    }

    #[tokio::test]
    async fn edits_submits_scrolls_and_quits_from_terminal_events() {
        let (mut command_tx, mut command_rx) = duplex(1024);

        let mut app = App {
            input: "ac".chars().collect(),
            cursor: 1,
            model_available: true,
            ..App::default()
        };

        app.transcript_scroll.set_extent(100, 10);

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.transcript_scroll.offset, 84);
        assert_eq!(app.input.iter().collect::<String>(), "a");

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.transcript_scroll.offset, 90);

        handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.transcript_scroll.offset, 87);

        app.input = "/help".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let mut submitted = [0; 16];
        let count = command_rx.read(&mut submitted).await.unwrap();

        assert_eq!(&submitted[..count], b"\"/help\"\n");
        assert!(app.transcript.contains("You | "));
        assert!(app.transcript.contains("/help"));
        assert_eq!(app.capture_interaction_output("Help response.\n> ").len(), 1);

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("You"));
        assert!(rendered.contains("/help"));

        app.model_available = false;
        app.input = "/clear".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(app.pending_clear);
        assert!(app.pending_interactions.is_empty());
        assert!(app.capture_interaction_output("Conversation cleared.\n> ").is_empty());

        app.observe_context_output("Conversation cleared.\n> ");

        assert!(app.transcript.is_empty());

        app.model_available = true;

        app.input = "/again".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            true,
        )
        .await
        .unwrap();

        assert_eq!(app.status, super::reconnect::DISCONNECTED);
        assert_eq!(app.input.iter().collect::<String>(), "/again");
        assert!(app.transcript.is_empty());

        app.input.clear();
        app.cursor = 0;

        assert!(
            handle_event(
                Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                &mut app,
                &mut command_tx,
                false,
            )
            .await
            .unwrap()
        );
    }

    #[tokio::test]
    async fn mouse_wheel_scrolls_the_message_box_when_pointer_is_over_it() {
        let (mut command_tx, _) = duplex(1024);

        let mut app = App {
            input: "one\ntwo\nthree\nfour\nfive\nsix".chars().collect(),
            input_area: Some(Rect::new(10, 10, 30, 5)),
            ..App::default()
        };

        app.input_scroll.set_extent(6, 3);

        handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 12,
                row: 12,
                modifiers: KeyModifiers::NONE,
            }),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.input_scroll.offset, 2);
        assert_eq!(app.transcript_scroll.offset, 0);

        handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 12,
                row: 12,
                modifiers: KeyModifiers::NONE,
            }),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.input_scroll.offset, 3);
    }

    #[test]
    fn scroll_state_pages_predictably_and_follows_only_from_the_end() {
        let mut scroll = ScrollState::default();

        scroll.set_extent(100, 10);

        assert_eq!(scroll.offset, 90);

        scroll.page_up();

        assert_eq!(scroll.offset, 81);
        assert!(!scroll.follow_end);

        scroll.set_extent(110, 10);

        assert_eq!(scroll.offset, 81);

        scroll.scroll_down(100);

        assert_eq!(scroll.offset, 100);
        assert!(scroll.follow_end);

        scroll.set_extent(120, 10);

        assert_eq!(scroll.offset, 110);
    }

    #[test]
    fn input_scroll_keeps_the_moving_cursor_visible() {
        let mut scroll = ScrollState::default();

        scroll.set_extent(20, 5);
        scroll.ensure_visible(2);

        assert_eq!(scroll.offset, 2);
        assert!(!scroll.follow_end);

        scroll.ensure_visible(19);

        assert_eq!(scroll.offset, 15);
        assert!(scroll.follow_end);
    }

    #[test]
    fn bounds_transcript_and_removes_protocol_prompts() {
        let mut app = App::default();

        app.push_output("> hello\n> world\n> ".into());

        assert_eq!(app.transcript, "hello\nworld\n");

        app.push_output("x".repeat(super::TRANSCRIPT_LIMIT + 1));

        assert_eq!(app.transcript.len(), super::TRANSCRIPT_LIMIT);
    }

    #[tokio::test]
    async fn keeps_terminal_history_and_restores_the_draft() {
        let (mut command_tx, _) = duplex(1024);

        let mut app = App {
            input: "draft".chars().collect(),
            cursor: 5,
            history: vec!["first".into(), "second".into()],
            ..App::default()
        };

        for code in [KeyCode::Up, KeyCode::Up, KeyCode::Down, KeyCode::Down] {
            handle_event(
                Event::Key(KeyEvent::new(code, KeyModifiers::NONE)),
                &mut app,
                &mut command_tx,
                false,
            )
            .await
            .unwrap();
        }

        assert_eq!(app.input.iter().collect::<String>(), "draft");
        assert_eq!(app.cursor, 5);
    }

    #[tokio::test]
    async fn types_the_text_the_layout_produces_and_ignores_modified_letters() {
        let (mut command_tx, _command_rx) = duplex(1024);
        let mut app = App::default();

        for (code, modifiers) in [
            (KeyCode::Char('A'), KeyModifiers::SHIFT),
            (KeyCode::Char('@'), KeyModifiers::NONE),
            (KeyCode::Char('x'), KeyModifiers::ALT),
            (KeyCode::Enter, KeyModifiers::ALT),
            (KeyCode::Char('['), KeyModifiers::CONTROL | KeyModifiers::ALT),
            (KeyCode::Esc, KeyModifiers::ALT),
        ] {
            let quit = handle_event(
                Event::Key(KeyEvent::new(code, modifiers)),
                &mut app,
                &mut command_tx,
                false,
            )
            .await
            .unwrap();

            assert!(!quit);
        }

        assert_eq!(app.input.iter().collect::<String>(), "A@\n[");

        app.input.clear();
        app.cursor = 0;

        let modified = handle_event(
            Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::SHIFT)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let released = handle_event(
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::Esc,
                KeyModifiers::NONE,
                crossterm::event::KeyEventKind::Release,
            )),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(!modified && !released);

        let pressed = handle_event(
            Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(pressed);
    }

    #[tokio::test]
    async fn accepts_multiline_input_and_persists_statusline() {
        let (mut command_tx, mut command_rx) = duplex(1024);

        let root =
            std::env::temp_dir().join(format!("krabb-tui-preferences-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();

        let mut app = App {
            input: "first".chars().collect(),
            cursor: 5,
            name: "Ada".into(),
            model: "model-1".into(),
            model_available: true,
            session: "work".into(),
            typewriter: true,
            statusline: StatuslineOptions::default(),
            preferences_path: root
                .join("data")
                .join("plugins")
                .join("tui")
                .join("preferences.toml"),
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        app.input.extend("second".chars());
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        app.input.extend("third".chars());
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        let mut submitted = Vec::new();

        command_rx.read_buf(&mut submitted).await.unwrap();

        assert_eq!(
            serde_json::from_slice::<String>(&submitted[..submitted.len() - 1]).unwrap(),
            "first\nsecond\nthird"
        );

        app.input = "/statusline".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(app.statusline_picker);

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(!app.statusline_picker);
        assert!(!app.statusline.model);

        save_preferences(&app.preferences_path, app.statusline, app.typewriter).unwrap();

        let saved = krabb_file::load(&app.preferences_path, 16 * 1024).unwrap().unwrap();

        let preferences: TuiPreferences =
            toml::from_str(&String::from_utf8(saved).unwrap()).unwrap();

        assert_eq!(preferences.statusline, app.statusline);

        assert_eq!(
            render_statusline(&app),
            "Ada | context: unavailable | session: work | workspace: unset"
        );

        assert_eq!(input_view(&"one\ntwo".chars().collect::<Vec<_>>(), 0, 80).rows.len(), 2);

        app.input = "/statusline reset".chars().collect();
        app.cursor = app.input.len();

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.statusline, StatuslineOptions::default());

        save_preferences(&app.preferences_path, app.statusline, app.typewriter).unwrap();

        let saved = krabb_file::load(&app.preferences_path, 16 * 1024).unwrap().unwrap();

        let preferences: TuiPreferences =
            toml::from_str(&String::from_utf8(saved).unwrap()).unwrap();

        assert_eq!(preferences.statusline, StatuslineOptions::default());
        assert!(preferences.typewriter);

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn switching_sessions_delivers_saved_history_to_the_conversation_view() {
        let root =
            std::env::temp_dir().join(format!("krabb-tui-session-view-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);
        let home = root.to_string_lossy().into_owned();

        crate::offline::control(
            &home,
            "session.ensure",
            serde_json::json!({"id": "tui-work", "model": "model-work"}),
        )
        .await
        .unwrap();

        for index in 0..20 {
            let role = if index % 2 == 0 { "user" } else { "assistant" };

            let sender = if role == "user" { Some("tui") } else { None };

            let content = format!("saved history message {index}");

            crate::offline::control(
                &home,
                "session.append",
                serde_json::json!({
                    "id": "tui-work",
                    "message": {
                        "id": format!("message-{index}"),
                        "session": "tui-work",
                        "role": role,
                        "sender": sender,
                        "content": [{"kind": "text", "text": content}]
                    }
                }),
            )
            .await
            .unwrap();
        }

        let (mut input_tx, input_rx) = duplex(4096);

        input_tx
            .write_all(b"/session switch missing\n/session switch work\n/quit\n")
            .await
            .unwrap();

        drop(input_tx);

        let (output_tx, mut output_rx) = duplex(16 * 1024);
        let (session_tx, mut session_rx) = tokio::sync::mpsc::unbounded_channel();
        let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

        drop(interrupt_tx);

        let engine = tokio::spawn(crate::run_with(
            input_rx,
            output_tx,
            crate::EngineConfig {
                home: home.clone(),
                plugin: "missing-model".into(),
                model: "model-main".into(),
                model_override: None,
                session: "tui-main".into(),
            },
            crate::local_aware,
            crate::EngineEvents { session: Some(session_tx), ..crate::EngineEvents::default() },
            interrupt_rx,
        ));

        let output = async {
            let mut output = String::new();
            output_rx.read_to_string(&mut output).await.unwrap();
            output
        };

        let (result, output) = tokio::join!(engine, output);

        result.unwrap().unwrap();

        let mut app = App {
            session: "tui-main".into(),
            model: "model-main".into(),
            model_available: true,
            statusline: StatuslineOptions {
                title: false,
                model: false,
                context: false,
                session: true,
                workspace: false,
                status: false,
            },
            ..App::default()
        };

        app.name = "Krabb".into();
        app.restore_session(session_rx.recv().await.unwrap());

        assert_eq!(app.session, "tui-work");
        assert_eq!(app.model, "model-work");
        assert!(app.transcript.contains("You\nsaved history message 0"));
        assert!(app.transcript.contains("saved history message 19"));

        assert!(super::wrap_transcript(&app.transcript, "Krabb", 60).iter().any(|row| {
            row.spans.iter().any(|span| span.content.contains("saved history message 19"))
        }));

        assert!(super::wrap_transcript(&app.transcript, "Krabb", 60).len() > 10);
        assert!(output.contains("Using session work."));
        assert!(output.contains("Session not found"));
        assert!(!app.transcript.contains("main"));
        assert_eq!(render_statusline(&app), "session: work");

        app.pending_model = Some("model-next".into());
        app.observe_context_output("Using mod");
        app.observe_context_output("el model-next.\n> ");

        assert_eq!(app.model, "model-next");

        app.pending_workspace = Some(None);
        app.observe_context_output("Workspace: not configured.\n> ");

        assert!(app.workspace.is_empty());

        app.transcript = "old conversation".into();
        app.pending_clear = true;
        app.observe_context_output("Conversation cleared.\n> ");

        assert!(app.transcript.is_empty());

        app.model_available = false;

        app.restore_session(super::SessionView {
            id: "plain".into(),
            model: crate::DEFAULT_MODEL.into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert_eq!(app.model, "unset");
        assert!(app.transcript.is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn marquee_scrolls_long_statusline_and_keeps_short_statusline_still() {
        assert_eq!(marquee_statusline("short", 10, 0), "short");
        assert_eq!(marquee_statusline("abcdefghij", 4, 0), "abcd");
        assert_eq!(marquee_statusline("abcdefghij", 4, 1), "bcde");
        assert_eq!(marquee_statusline("a界bc", 4, 0), "a界b");
    }

    fn view(input: &str, cursor: usize, width: u16) -> (Vec<String>, (u16, u16)) {
        let input = input.chars().collect::<Vec<_>>();
        let view = input_view(&input, cursor, width);

        (view.rows, view.cursor)
    }

    #[test]
    fn input_view_wraps_by_character_behind_the_bar() {
        assert_eq!(view("", 0, 19), (vec!["▌ ".to_owned()], (2, 0)));
        assert_eq!(view("abcdef", 3, 5), (vec!["▌ abc".to_owned(), "▌ def".to_owned()], (2, 1)));

        assert_eq!(
            view("abcdef", 6, 5),
            (vec!["▌ abc".to_owned(), "▌ def".to_owned(), "▌ ".to_owned()], (2, 2))
        );

        assert_eq!(view("abcd", 4, 5), (vec!["▌ abc".to_owned(), "▌ d".to_owned()], (3, 1)));
    }

    #[test]
    fn input_view_puts_every_explicit_line_behind_the_bar() {
        assert_eq!(view("ab\ncd", 5, 19), (vec!["▌ ab".to_owned(), "▌ cd".to_owned()], (4, 1)));
        assert_eq!(view("ab\ncd", 2, 19).1, (4, 0));
        assert_eq!(view("ab\n", 3, 19), (vec!["▌ ab".to_owned(), "▌ ".to_owned()], (2, 1)));

        assert_eq!(
            view("abc\nd", 3, 5),
            (vec!["▌ abc".to_owned(), "▌ ".to_owned(), "▌ d".to_owned()], (2, 1))
        );
    }

    #[test]
    fn input_view_measures_wide_characters_by_columns() {
        assert_eq!(view("界", 1, 7), (vec!["▌ 界".to_owned()], (4, 0)));
        assert_eq!(view("a界b", 3, 5), (vec!["▌ a界".to_owned(), "▌ b".to_owned()], (3, 1)));
        assert_eq!(view("ab界", 2, 5), (vec!["▌ ab".to_owned(), "▌ 界".to_owned()], (2, 1)));
        assert_eq!(view("ab😀", 3, 5).1, (4, 1));
    }

    #[test]
    fn marquee_moves_slowly_without_glow_or_cursor_on_its_row() {
        assert_eq!(STATUSLINE_SCROLL_INTERVAL, Duration::from_millis(300));

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        let mut app = App {
            name: "Krabb".into(),
            model: "provider/model-with-a-long-name".into(),
            session: "session-with-a-long-name".into(),
            workspace: "workspace-with-a-long-name".into(),
            statusline_started: Some(std::time::Instant::now()),
            ..App::default()
        };

        for offset in [0, 1, 2] {
            app.statusline_started =
                Some(std::time::Instant::now() - STATUSLINE_SCROLL_INTERVAL * offset);

            terminal.draw(|frame| draw(frame, &mut app)).unwrap();

            let statusline_area = app.input_area.unwrap();
            let statusline_y = terminal.backend().buffer().area().bottom() - 1;

            let statusline = (0..terminal.backend().buffer().area().width)
                .map(|x| terminal.backend().buffer()[(x, statusline_y)].symbol())
                .collect::<String>();

            let cursor = terminal.backend().cursor_position();

            assert!(terminal.backend().cursor_visible());
            assert_ne!(cursor.y, statusline_y);
            assert!(statusline_area.contains(cursor));
            assert!(!statusline.contains('█'));
        }

        assert_ne!(marquee_statusline("abcdefghij", 4, 0), marquee_statusline("abcdefghij", 4, 1));
    }

    #[test]
    fn marquee_cursor_stays_inside_the_composer() {
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        let mut app = App {
            name: "Krabb".into(),
            model: "provider/model-with-a-long-name".into(),
            session: "session-with-a-long-name".into(),
            workspace: "workspace-with-a-long-name".into(),
            statusline_started: Some(std::time::Instant::now()),
            ..App::default()
        };

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let position = terminal.backend().cursor_position();
        let input_area = app.input_area.unwrap();

        assert!(terminal.backend().cursor_visible());
        assert!(input_area.contains(position));
        assert!(position.y < 11);
    }

    #[test]
    fn bounds_history_and_handles_empty_navigation() {
        let mut app = App::default();

        app.history_up();
        app.history_down();

        for index in 0..=INPUT_HISTORY_LIMIT {
            app.remember_input(&format!("line-{index}"));
        }

        assert_eq!(app.history.len(), INPUT_HISTORY_LIMIT);
        assert_eq!(app.history.first().map(String::as_str), Some("line-1"));
    }

    #[test]
    fn keeps_new_output_visible_and_supports_scrollback() {
        let transcript = (0..40).map(|line| format!("line {line}\n")).collect::<String>();
        let backend = TestBackend::new(80, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = App { transcript, ..App::default() };

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("line 39"));

        app.transcript_scroll.scroll_up(10);
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(!rendered.contains("line 39"));
        assert!(rendered.contains("line 29"));
    }
}
