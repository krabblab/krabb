mod catalog;
mod deliveries;
pub(crate) mod dialog;
mod events;
mod history;
mod journals;
mod queue;
mod replies;
mod runs;
mod sessions;
mod tasks;
mod turns;
mod worktrees;

pub(crate) use tasks::{
    CHECKPOINT_LIMIT as TASK_CHECKPOINT_LIMIT, CHECKPOINT_SAVED, Input, OperationPhase,
    STALL_LIMIT, ScheduleRun, Task, TaskStatus, TokensExhausted, UNSAVED_LIMIT,
};

pub(crate) use tasks::Approval;
#[cfg(all(test, unix))]
pub(crate) use tasks::LIMIT as TASK_LIMIT;

pub use runs::{Receipt, Run, Target};

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::Duration,
    time::{SystemTime, UNIX_EPOCH},
};

use krabb_core::types::{Content, ContextUsage, Message, Role};
use krabb_file::{load as load_file, private as private_file, save as save_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use catalog::*;
use events::*;

pub use worktrees::{remove_worktree, rename_worktree};

pub const LIMIT: usize = 100;
/// How long after a cancelled session last changed a channel message still counts as sent
/// before the cancel, in the seconds `now` counts in. Channels deliver what was already sent
/// at their next poll.
const CANCEL_WINDOW: u64 = 10;
pub const POISONED: &str = "Session lock is poisoned.";
const WORK_SESSION_LIMIT: usize = 1_000;
const SEEN_LIMIT: usize = 10_000;
const SEEN_KEY_LIMIT: usize = 4 * 1024;
pub(crate) const BYTE_LIMIT: u64 = 32 * 1024 * 1024;
pub const TUI_RESERVATION_TTL: u64 = krabb_core::session::RESERVATION_TTL_SECONDS;

// Half the record limit, leaving room for a compacted copy of recent history.
const HISTORY_BYTES: u64 = BYTE_LIMIT / 2 - 1024 * 1024;

pub fn compact_messages(messages: &mut Vec<Message>, most: usize) {
    let mut sizes = messages.iter().map(message_bytes).collect::<Vec<_>>();
    let mut total = sizes.iter().sum::<u64>();

    while messages.len() > most || total > HISTORY_BYTES {
        // The latest question and the newest message keep the turn in progress meaningful.
        let question = messages.iter().rposition(|message| message.role == Role::User);

        let Some((start, end)) = oldest_group(messages, question) else {
            break;
        };

        if end + 1 == messages.len() {
            break;
        }

        messages.drain(start..=end);
        total -= sizes.drain(start..=end).sum::<u64>();
    }
}

fn message_bytes(message: &Message) -> u64 {
    struct Count(u64);

    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len() as u64;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut count = Count(0);

    let _ = serde_json::to_writer(&mut count, message);

    count.0
}

pub fn remove_oldest_message_group(messages: &mut Vec<Message>, protected: Option<usize>) -> bool {
    let Some((start, end)) = oldest_group(messages, protected) else {
        return false;
    };

    messages.drain(start..=end);
    true
}

fn oldest_group(messages: &[Message], protected: Option<usize>) -> Option<(usize, usize)> {
    let mut index = 0;

    while index < messages.len() {
        if messages[index].role == Role::System {
            index += 1;
            continue;
        }

        let (start, end) = message_group(messages, index);

        if protected.is_none_or(|protected| protected < start || protected > end) {
            return Some((start, end));
        }

        index = end + 1;
    }

    None
}

fn message_group(messages: &[Message], index: usize) -> (usize, usize) {
    let mut start = index;

    if messages[index].role == Role::Tool {
        while start > 0 && messages[start - 1].role == Role::Tool {
            start -= 1;
        }

        if start > 0 && messages[start - 1].role == Role::Assistant {
            start -= 1;
        }
    }

    let mut end = start;

    if messages[start].role == Role::Assistant {
        while messages.get(end + 1).is_some_and(|message| message.role == Role::Tool) {
            end += 1;
        }
    }

    (start, end)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    #[default]
    Conversation,
    Foreground,
    Schedule,
    #[serde(rename = "job")]
    Task,
}

impl SessionKind {
    /// Whether a person is waiting on this conversation, rather than a schedule or task.
    pub fn interactive(self) -> bool {
        matches!(self, Self::Conversation | Self::Foreground)
    }
}

/// The conversation prefix a task journal reads instead of keeping a copy.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub through: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub kind: SessionKind,
    /// The context a remote client named this conversation by, such as an A2A `contextId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<krabb_core::scope::Principal>,
    pub model: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing)]
    scheduled: bool,
    #[serde(default)]
    pub origin: Option<super::origin::Origin>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub isolated: Option<PathBuf>,
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub chat: Option<String>,
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default = "direct")]
    pub private: bool,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<Reference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<dialog::Control>,
    #[serde(default)]
    pub references: Vec<krabb_core::reply::Reply>,
    #[serde(default)]
    pub compacted_through: Option<String>,
    #[serde(default)]
    pub compacted_context: Option<Vec<Message>>,
    #[serde(default)]
    pub context_usage: Option<ContextUsage>,
    #[serde(default)]
    pub queued: Vec<Message>,
    #[serde(default)]
    pub queue_roles: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub inflight: Option<Message>,
    #[serde(default)]
    pub reservation_until: Option<u64>,
    #[serde(default)]
    pub reservation_owner: Option<String>,
    #[serde(skip)]
    pub(crate) reservation_active: bool,
    /// The queued message a reservation moved into the conversation before its turn began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<String>,
    #[serde(default)]
    pub inflight_roles: Vec<String>,
    #[serde(default)]
    pub stream_delivery: Option<String>,
    #[serde(default = "unsafe_phase")]
    pub phase: String,
    pub status: String,
    pub created: u64,
    pub updated: u64,
}

impl Session {
    /// Puts a queued message whose turn never began back at the head of the queue, so a window
    /// that crashed or a reservation that expired loses no message.
    pub(crate) fn requeue_start(&mut self) {
        let Some(id) = self.starting.take() else {
            return;
        };

        let found = self.messages.iter().rposition(|message| message.id == id);

        if let Some(index) = found.filter(|index| *index + 1 == self.messages.len()) {
            let message = self.messages.remove(index);

            self.queued.insert(0, message);
        }
    }

    fn new(id: String, model: String, kind: SessionKind, pinned: bool) -> Self {
        let now = now();

        Self {
            id,
            kind,
            context: None,
            source: None,
            model,
            pinned,
            scheduled: false,
            origin: None,
            workspace: None,
            isolated: None,
            directory: None,
            archived: false,
            channel: None,
            chat: None,
            thread: None,
            private: true,
            messages: Vec::new(),
            original: None,
            reference: None,
            commands: Vec::new(),
            references: Vec::new(),
            compacted_through: None,
            compacted_context: None,
            context_usage: None,
            queued: Vec::new(),
            queue_roles: BTreeMap::new(),
            inflight: None,
            reservation_until: None,
            reservation_owner: None,
            reservation_active: false,
            starting: None,
            inflight_roles: Vec::new(),
            stream_delivery: None,
            phase: safe(),
            status: "idle".into(),
            created: now,
            updated: now,
        }
    }

    pub fn is_work(&self) -> bool {
        self.kind != SessionKind::Conversation
    }

    pub fn conversation(&self) -> impl DoubleEndedIterator<Item = &Message> {
        self.messages.iter()
    }

    pub fn context(&self) -> Vec<Message> {
        let messages = if let (Some(context), Some(watermark)) =
            (&self.compacted_context, &self.compacted_through)
        {
            let start = self
                .messages
                .iter()
                .rposition(|message| &message.id == watermark)
                .map_or(0, |index| index + 1);
            context.iter().chain(&self.messages[start..]).cloned().collect::<Vec<_>>()
        } else {
            self.messages.clone()
        };

        let mut messages = messages;

        if self.is_work()
            && let Some(original) = &self.original
            && original.role == Role::User
            && original.session == self.id
            && !messages
                .iter()
                .any(|message| message.id == original.id && message.role == Role::User)
        {
            messages.insert(0, original.clone());
        }

        messages
    }
}

impl Session {
    /// A running, stopping, or pending reply still owns the conversation.
    pub fn replying(&self) -> bool {
        self.status == "working" || self.inflight.is_some() || !self.queued.is_empty()
    }

    pub fn has_live_tui_reservation(&self) -> bool {
        self.status == "working"
            && self.inflight.is_none()
            && (self.reservation_active
                || !reservation_expired(self.reservation_until, self.updated, now()))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Delivery {
    pub id: String,
    pub channel: String,
    pub chat: String,
    #[serde(default = "direct")]
    pub private: bool,
    #[serde(default)]
    pub thread: Option<String>,
    pub text: String,
    pub attempts: u32,
    pub created: u64,
    #[serde(default)]
    pub status: DeliveryStatus,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub updated: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    #[default]
    Pending,
    Sending,
    Streaming,
    Uncertain,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Store {
    pub sessions: BTreeMap<String, Session>,
    #[serde(default, rename = "jobs")]
    pub tasks: BTreeMap<String, Task>,
    #[serde(default)]
    pub runs: BTreeMap<String, Run>,
    #[serde(default)]
    deferred: BTreeMap<String, Vec<serde_json::Value>>,
    #[serde(default)]
    deferred_acknowledged: BTreeSet<String>,
    #[serde(default)]
    pub outbox: Vec<Delivery>,
    #[serde(default)]
    pub dead: Vec<Delivery>,
    #[serde(default)]
    pub offsets: BTreeMap<String, i64>,
    #[serde(default)]
    pub seen: BTreeMap<String, u64>,
    #[serde(default)]
    pub(crate) retired: Vec<tasks::retired::Retired>,
    #[serde(skip)]
    path: Option<PathBuf>,
    #[serde(skip)]
    pub(crate) media_root: Option<PathBuf>,
    #[serde(skip)]
    pub(crate) admissions: super::media::Admissions,
    /// The settings of the daemon. A command that only reads or repairs keeps the defaults.
    #[serde(skip)]
    pub(crate) limits: super::limits::Config,
    #[serde(skip)]
    swept: std::cell::RefCell<Option<BTreeMap<String, String>>>,
    #[cfg(test)]
    #[serde(skip)]
    pub(super) record_limit: Option<u64>,
}

/// Version 16 may hold `task-<digits>` IDs, so earlier releases refuse it rather than misread them.
const CATALOG_VERSION: u8 = 16;

const RESERVED: &str = "Task and schedule session IDs are reserved.\nChoose a session ID that does \
    not start with `task-`, `job-`, or `schedule-`.";

pub(crate) const SYSTEM_CONTEXT: &str = "krabb-context-";
/// The delivery ID suffix of a best-effort progress notice.
pub(crate) const PROGRESS: &str = "-progress";
const ACCOUNT_VERSION: u8 = 8;
const INPUT_VERSION: u8 = 10;
const RETRY_VERSION: u8 = 11;

#[derive(Debug, Deserialize, Serialize)]
struct SessionIndex {
    version: u8,
    #[serde(default, rename = "jobs")]
    tasks: BTreeMap<String, Task>,
    #[serde(default)]
    journals: BTreeSet<String>,
    #[serde(default)]
    isolated: BTreeMap<String, PathBuf>,
    sessions: BTreeMap<String, String>,
    #[serde(default)]
    runs: BTreeMap<String, Run>,
    #[serde(default)]
    clients: Option<ClientState>,
    #[serde(default)]
    deliveries: Option<DeliveryIndex>,
    #[serde(default)]
    retired: Vec<tasks::retired::Retired>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct ClientState {
    deferred: BTreeMap<String, Vec<serde_json::Value>>,
    deferred_acknowledged: BTreeSet<String>,
    offsets: BTreeMap<String, i64>,
    seen: BTreeMap<String, u64>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct DeliveryIndex {
    outbox: Vec<String>,
    dead: Vec<String>,
}

/// Ends a turn SESSION left in flight when its worker stopped, as a restart does: a message no
/// mutating tool touched goes back to the front of the queue, and the session reads interrupted.
/// A TUI reservation without a message is a live claim, not a lost turn. Returns whether it
/// ended one.
fn interrupt(session: &mut Session) -> bool {
    let tui_reservation = session.status == "working"
        && session.inflight.is_none()
        && session.reservation_until.is_some();

    if tui_reservation || (session.status != "working" && session.inflight.is_none()) {
        return false;
    }

    let roles = std::mem::take(&mut session.inflight_roles);

    session.stream_delivery = None;

    if let Some(message) = session.inflight.take()
        && session.status != "cancelled"
        && session.phase == "safe"
    {
        if !roles.is_empty() {
            session.queue_roles.insert(message.id.clone(), roles);
        }

        session.queued.insert(0, message);
    }

    session.phase = safe();

    session.status = "interrupted".into();
    session.reservation_until = None;
    session.reservation_owner = None;

    true
}

impl Store {
    pub fn load(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let path = path.into();

        if session_catalog(&path) {
            let mut store = load_catalog(&path)?;

            if store.normalize_restart()? {
                store.save()?;
            }

            return Ok(store);
        }

        let bytes = match load_file(&path, BYTE_LIMIT) {
            Ok(bytes) => bytes,

            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                private_file(&path)?;
                load_file(&path, BYTE_LIMIT)?
            }

            Err(error) => return Err(error),
        };

        let Some(bytes) = bytes else {
            return Ok(Self { path: Some(path), ..Self::default() });
        };

        let text = String::from_utf8(bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;

        let document: serde_json::Value =
            serde_json::from_str(&text).map_err(std::io::Error::other)?;

        let mut store: Self =
            serde_json::from_value(document.clone()).map_err(std::io::Error::other)?;

        let mut changed = store.migrate_tasks(None);

        changed |= migrate_schedule_sessions(&mut store, document.get("sessions"));

        changed |= migrate_delivery_routes(
            &mut store.outbox,
            document.get("outbox"),
            &store.sessions,
            true,
        )?;

        changed |=
            migrate_delivery_routes(&mut store.dead, document.get("dead"), &store.sessions, false)?;

        changed |= store.normalize_restart()?;

        store.path = Some(path);

        if changed {
            store.save()?;
        }

        Ok(store)
    }

    fn normalize_restart(&mut self) -> std::io::Result<bool> {
        self.validate_tasks()?;

        let mut changed = self.recover_tasks()?;
        let mut managed: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();

        for task in self.tasks.values() {
            if let Some(request) = &task.request {
                managed.entry(task.origin.session.clone()).or_default().insert(request.clone());
            }
        }

        for (id, session) in &mut self.sessions {
            if let Some(requests) = managed.get(id) {
                let before = session.queued.len();

                session.queued.retain(|message| !requests.contains(&message.id));
                session.queue_roles.retain(|request, _| !requests.contains(request));
                changed |= before != session.queued.len();

                let request = session.inflight.as_ref().or_else(|| {
                    session.reservation_owner.as_ref()?;
                    session.conversation().rev().find(|message| message.role == Role::User)
                });

                if request.is_some_and(|message| requests.contains(&message.id)) {
                    session.inflight = None;
                    session.inflight_roles.clear();
                    session.reservation_active = false;
                    session.reservation_owner = None;
                    session.reservation_until = None;
                    session.status = "idle".into();
                    session.phase = safe();
                    changed = true;
                }
            }

            if session.kind == SessionKind::Conversation && session.scheduled {
                session.kind = if self.tasks.contains_key(id) {
                    SessionKind::Task
                } else {
                    SessionKind::Schedule
                };

                changed = true;
            }

            session.scheduled = false;

            if !valid(id) || session.id != *id {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Session state contains an invalid ID.",
                ));
            }

            let message_count = session.messages.len();

            // A command that opens the file does not know the setting, so it cuts nothing the
            // daemon may keep.
            compact_messages(&mut session.messages, super::limits::MOST_MESSAGES);
            changed |= session.messages.len() != message_count;

            if session.inflight.is_some() && session.queued.len() > LIMIT {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Session recovery queue exceeds the temporary lease bound.",
                ));
            }

            if session.queued.len() > LIMIT && session.inflight.is_none() {
                session.queued.drain(..session.queued.len() - LIMIT);
            }

            session
                .queue_roles
                .retain(|id, _| session.queued.iter().any(|message| &message.id == id));

            changed |= interrupt(session);
        }

        let total = self.outbox.len();

        self.outbox.retain(|delivery| !delivery.id.ends_with(PROGRESS));
        changed |= self.outbox.len() != total;

        for delivery in &mut self.outbox {
            if delivery.updated == 0 {
                delivery.updated = delivery.created;
                changed = true;
            }

            if matches!(delivery.status, DeliveryStatus::Sending | DeliveryStatus::Streaming) {
                delivery.status = DeliveryStatus::Uncertain;
                delivery.last_error = Some("The daemon stopped during channel delivery.".into());
                delivery.updated = now();
                changed = true;
            }
        }

        let mut users =
            self.sessions.values().filter(|session| !session.is_work()).collect::<Vec<_>>();

        let mut schedules =
            self.sessions.values().filter(|session| session.is_work()).collect::<Vec<_>>();

        users.sort_by_key(|session| session.updated);
        schedules.sort_by_key(|session| session.updated);

        let origins = self
            .tasks
            .values()
            .filter(|task| task.protected())
            .map(|task| task.origin.session.as_str())
            .collect::<BTreeSet<_>>();

        let discarded = users
            .iter()
            .filter(|session| !origins.contains(session.id.as_str()))
            .take(users.len().saturating_sub(LIMIT))
            .chain(
                schedules
                    .iter()
                    .filter(|session| !self.tasks.get(&session.id).is_some_and(Task::protected))
                    .take(schedules.len().saturating_sub(WORK_SESSION_LIMIT)),
            )
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();

        for id in discarded {
            self.sessions.remove(&id);
            changed = true;
        }

        if self.outbox.len() > LIMIT {
            self.outbox.drain(..self.outbox.len() - LIMIT);
        }

        if self.dead.len() > LIMIT {
            self.dead.drain(..self.dead.len() - LIMIT);
        }

        if self.offsets.len() > LIMIT {
            let excess = self.offsets.len() - LIMIT;
            let keys = self.offsets.keys().take(excess).cloned().collect::<Vec<_>>();

            for key in keys {
                self.offsets.remove(&key);
            }
        }

        trim_seen(&mut self.seen, None);

        Ok(changed)
    }

    /// Upgrades saved tasks from an older catalog `version`; a legacy document has none.
    fn migrate_tasks(&mut self, version: Option<u8>) -> bool {
        let older = |target| version.is_none_or(|version| version < target);
        let mut changed = false;

        if older(ACCOUNT_VERSION) {
            for task in self.tasks.values_mut().filter(|task| task.budget.is_none()) {
                task.budget = Some(krabb_core::execution::budget::Budget::legacy());
                changed = true;
            }
        }

        if older(INPUT_VERSION) {
            changed |= self.migrate_inputs();
        }

        if older(RETRY_VERSION) {
            changed |= self.migrate_retries();
        }

        changed
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.validate_tasks()?;

        let Some(path) = &self.path else {
            return Ok(());
        };

        if session_catalog(path) {
            save_catalog(path, self)?;
        } else {
            let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;

            if bytes.len() as u64 > BYTE_LIMIT {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::FileTooLarge,
                    "Session state exceeds the size limit.",
                ));
            }

            save_file(path, bytes)?;
        }

        let home = home_of(path);
        let root = self.media_root.clone().or_else(|| home.as_deref().map(crate::media_root_at));

        if let Some(root) = root {
            let deferred = self.deferred.values().flatten();

            // Reclaim only after the new reference set is durable. Failure cannot undo a save.
            match super::media::reclaim(home.as_deref(), &root, self, deferred) {
                // Files go first and their entries after, so a crash in between leaves only
                // entries without files, which the next start prunes.
                Ok(removed) if removed > 0 => {
                    if let Some(home) = &home {
                        crate::storage::prune(home);
                    }
                }

                Ok(_) => {}

                Err(error) => {
                    tracing::warn!(kind = ?error.kind(), "Retained media cleanup failed.")
                }
            }
        }

        Ok(())
    }

    fn change(&mut self, update: impl FnOnce(&mut Self)) -> std::io::Result<()> {
        let previous = self.sessions.clone();

        let runs = self.runs.clone();
        let tasks = self.tasks.clone();
        let outbox = self.outbox.clone();
        let dead = self.dead.clone();
        let offsets = self.offsets.clone();
        let seen = self.seen.clone();
        let deferred = self.deferred.clone();
        let deferred_acknowledged = self.deferred_acknowledged.clone();
        let retired = self.retired.clone();
        let path = self.path.clone();

        update(self);

        if let Err(error) = self.save() {
            self.sessions = previous;
            self.runs = runs;
            self.tasks = tasks;
            self.outbox = outbox;
            self.dead = dead;
            self.offsets = offsets;
            self.seen = seen;
            self.deferred = deferred;
            self.deferred_acknowledged = deferred_acknowledged;
            self.retired = retired;
            self.path = path;
            return Err(error);
        }

        Ok(())
    }

    pub(crate) fn atomic<T>(
        &mut self,
        update: impl FnOnce(&mut Self) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let mut candidate = self.clone();
        candidate.path = None;
        let result = update(&mut candidate)?;
        candidate.path = self.path.clone();
        candidate.save()?;
        *self = candidate;
        Ok(result)
    }

    fn update_delivery(
        &mut self,
        id: &str,
        update: impl FnOnce(&mut Delivery),
    ) -> std::io::Result<()> {
        if !self.outbox.iter().any(|delivery| delivery.id == id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Delivery was not found.",
            ));
        }

        self.change(|store| {
            if let Some(delivery) = store.outbox.iter_mut().find(|delivery| delivery.id == id) {
                update(delivery);
            }
        })
    }
}

fn is_schedule_session(id: &str) -> bool {
    id.strip_prefix("schedule-").is_some_and(|task_id| {
        !task_id.is_empty() && task_id.bytes().all(|byte| byte.is_ascii_digit())
    })
}

pub(crate) fn is_task_session(id: &str) -> bool {
    krabb_core::task::id(id)
}

pub fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn direct() -> bool {
    true
}

fn safe() -> String {
    "safe".into()
}

fn unsafe_phase() -> String {
    "unsafe".into()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |value| value.as_secs())
}

fn reservation_expired(until: Option<u64>, updated: u64, current: u64) -> bool {
    until.map_or_else(
        || updated.saturating_add(TUI_RESERVATION_TTL) <= current,
        |until| until <= current,
    )
}

#[cfg(test)]
mod tests;
