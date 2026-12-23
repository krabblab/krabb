//! Creates, routes, renames, forks, archives, and removes sessions.

use super::*;

impl Store {
    pub fn create(
        &mut self,
        id: impl Into<String>,
        model: impl Into<String>,
    ) -> std::io::Result<()> {
        self.create_session(id.into(), model.into(), SessionKind::Conversation, true)
    }

    fn create_session(
        &mut self,
        id: String,
        model: String,
        kind: SessionKind,
        pinned: bool,
    ) -> std::io::Result<()> {
        if !valid(&id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Session ID must contain lowercase letters, digits, or hyphens.",
            ));
        }

        let (reserved, message) = match kind {
            SessionKind::Conversation => {
                (is_schedule_session(&id) || is_task_session(&id), RESERVED)
            }

            SessionKind::Schedule => {
                (!is_schedule_session(&id), "Scheduled session ID is invalid.")
            }

            SessionKind::Task | SessionKind::Foreground => {
                (!is_task_session(&id), "Task session ID is invalid.")
            }
        };

        if reserved {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, message));
        }

        if model.trim().is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Model must not be empty.",
            ));
        }

        if self.sessions.contains_key(&id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Session already exists.",
            ));
        }

        let (count, limit, full_message) = if kind != SessionKind::Conversation {
            (self.work_session_count(), WORK_SESSION_LIMIT, "Scheduled session capacity is full.")
        } else {
            (
                self.user_session_count(),
                LIMIT,
                "Session limit reached, so remove an old session first.",
            )
        };

        if count >= limit {
            return Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, full_message));
        }

        self.change(|store| {
            store.sessions.insert(id.clone(), Session::new(id, model, kind, pinned));
        })
    }

    pub fn ensure(
        &mut self,
        id: impl Into<String>,
        model: impl Into<String>,
    ) -> std::io::Result<()> {
        let id = id.into();

        if !self.sessions.contains_key(&id) {
            self.create(id, model)?;
        }

        Ok(())
    }

    pub fn ensure_channel(&mut self, id: &str, model: &str) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(id) else {
            return self.create_session(id.into(), model.into(), SessionKind::Conversation, false);
        };

        if session.pinned || session.model == model || session.status == "working" {
            return Ok(());
        }

        self.change(|store| {
            let session = store.sessions.get_mut(id).unwrap();
            session.model = model.into();
            session.context_usage = None;
            session.updated = now();
        })
    }

    /// Builds the session a schedule ran in before its runs became tasks, which saved stores
    /// still hold.
    #[cfg(test)]
    pub fn ensure_schedule(
        &mut self,
        id: impl Into<String>,
        model: impl Into<String>,
    ) -> std::io::Result<()> {
        self.ensure_work(id.into(), model.into(), SessionKind::Schedule)
    }

    pub fn ensure_task(&mut self, id: &str, model: &str) -> std::io::Result<()> {
        self.ensure_work(id.into(), model.into(), SessionKind::Task)
    }

    fn ensure_work(&mut self, id: String, model: String, kind: SessionKind) -> std::io::Result<()> {
        if !(match kind {
            SessionKind::Schedule => is_schedule_session(&id),
            SessionKind::Task | SessionKind::Foreground => is_task_session(&id),
            SessionKind::Conversation => false,
        }) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Scheduled session ID is invalid.",
            ));
        }

        if let Some(session) = self.sessions.get(&id) {
            if session.kind == kind {
                return Ok(());
            }

            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Session ID is already used by a non-scheduled session.",
            ));
        }

        if self.work_session_count() >= WORK_SESSION_LIMIT {
            let oldest = self
                .sessions
                .values()
                .filter(|session| session.is_work())
                .filter(|session| session.status != "working" && session.inflight.is_none())
                .filter(|session| !self.tasks.get(&session.id).is_some_and(Task::protected))
                .min_by_key(|session| session.updated)
                .map(|session| session.id.clone())
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "Scheduled session capacity is full.",
                    )
                })?;

            self.remove_deep(&oldest)?;
        }

        self.create_session(id, model, kind, true)
    }

    /// Whether no further conversation fits. Task and schedule sessions have a limit of their
    /// own, so they never count against the conversations a channel may open.
    pub(crate) fn full(&self) -> bool {
        self.user_session_count() >= LIMIT
    }

    /// Whether the conversation ID does not exist and finds no room.
    pub(crate) fn crowded(&self, id: &str) -> bool {
        self.full() && !self.sessions.contains_key(id)
    }

    pub(super) fn user_session_count(&self) -> usize {
        self.sessions.values().filter(|session| !session.is_work()).count()
    }

    pub(super) fn work_session_count(&self) -> usize {
        self.sessions.values().filter(|session| session.is_work()).count()
    }

    pub fn rename_session(&mut self, source: &str, target: &str) -> std::io::Result<()> {
        if !valid(source) || !valid(target) || source == target {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Session ID is invalid.",
            ));
        }

        if self.sessions.contains_key(target) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Session already exists.",
            ));
        }

        let mut session = self.sessions.get(source).cloned().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Session was not found.")
        })?;

        if session.is_work() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "A task or scheduled session cannot be renamed.",
            ));
        }

        if is_schedule_session(target) || is_task_session(target) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, RESERVED));
        }

        if session.channel.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "A channel-backed session cannot be renamed.",
            ));
        }

        if session.reservation_active || session.status == "working" || session.inflight.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "A working session cannot be renamed.",
            ));
        }

        if session.isolated.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Disable worktrees and resume this session before renaming it.",
            ));
        }

        session.id = target.to_owned();

        session.updated = now();

        for message in session.messages.iter_mut().chain(session.queued.iter_mut()) {
            message.session = target.to_owned();
        }

        if let Some(message) = &mut session.inflight {
            message.session = target.to_owned();
        }

        self.change(|store| {
            store.sessions.remove(source);
            store.sessions.insert(target.to_owned(), session);

            for task in store.tasks.values_mut().filter(|task| task.origin.session == source) {
                task.origin.session = target.into();

                if matches!(task.origin.source(), krabb_core::scope::Principal::Client(_)) {
                    task.origin.chat = target.into();
                }
            }

            for session in store.sessions.values_mut() {
                if let Some(origin) = &mut session.origin
                    && origin.session == source
                {
                    origin.session = target.into();

                    if matches!(origin.source(), krabb_core::scope::Principal::Client(_)) {
                        origin.chat = target.into();
                    }
                }
            }
        })
    }

    pub fn archive_session(&mut self, id: &str, archived: bool) -> std::io::Result<()> {
        let session = self.sessions.get(id).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Session was not found.")
        })?;

        if session.status == "working" || session.inflight.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "A working session cannot be archived.",
            ));
        }

        self.change(|store| {
            let session = store.sessions.get_mut(id).expect("session was checked above");
            session.archived = archived;
            session.updated = now();
        })
    }

    pub fn origin(
        &mut self,
        id: &str,
        origin: Option<crate::origin::Origin>,
    ) -> std::io::Result<()> {
        let current = self.sessions.get(id).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Scheduled session was not found.")
        })?;

        if !current.is_work() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Only schedules have an execution origin.",
            ));
        }

        if current.origin == origin {
            return Ok(());
        }

        self.change(|store| {
            store.sessions.get_mut(id).expect("session was checked").origin = origin;
        })
    }

    pub fn route(
        &mut self,
        id: &str,
        channel: &str,
        chat: &str,
        thread: Option<&str>,
        private: bool,
    ) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        };

        let source = krabb_core::scope::Principal::Channel(channel.into());

        if session.source.as_ref() == Some(&source)
            && session.channel.as_deref() == Some(channel)
            && session.chat.as_deref() == Some(chat)
            && session.thread.as_deref() == thread
            && session.private == private
        {
            return Ok(());
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.channel = Some(channel.into());
                session.source = Some(source);
                session.chat = Some(chat.into());
                session.thread = thread.map(str::to_owned);
                session.private = private;
            }
        })
    }

    pub fn client(&mut self, id: &str, client: &str) -> std::io::Result<()> {
        if !valid(client) || !self.sessions.contains_key(id) {
            return Err(std::io::Error::other("A valid client and existing session are required."));
        }

        if self.sessions[id].is_work() {
            return Err(std::io::Error::other("Internal work cannot attach a client endpoint."));
        }

        let source = krabb_core::scope::Principal::Client(client.into());

        let session = &self.sessions[id];

        if session.channel.is_some()
            || (session.source.as_ref() == Some(&source)
                && session.chat.is_none()
                && session.thread.is_none()
                && !session.private)
        {
            return Ok(());
        }

        self.change(|store| {
            let session = store.sessions.get_mut(id).unwrap();
            session.source = Some(source);
            session.channel = None;
            session.chat = None;
            session.thread = None;
            session.private = false;
        })
    }

    /// Records the context a remote client named session ID by, once.
    pub fn set_context(&mut self, id: &str, context: &str) -> std::io::Result<()> {
        if self.sessions.get(id).is_none_or(|session| session.context.is_some()) {
            return Ok(());
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.context = Some(context.to_owned());
            }
        })
    }

    pub fn set_model(&mut self, id: &str, model: &str) -> std::io::Result<()> {
        if model.trim().is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Model must not be empty.",
            ));
        }

        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        if model == "inherit" && self.sessions[id].channel.is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Only channel sessions can inherit a model.",
            ));
        }

        self.change(|store| {
            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            session.pinned = model != "inherit";

            if session.pinned {
                session.model = model.into();
            }

            session.context_usage = None;
            session.updated = now();
        })
    }

    pub fn set_context_usage(&mut self, id: &str, usage: ContextUsage) -> std::io::Result<()> {
        if usage.limit == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Context usage is invalid.",
            ));
        }

        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.context_usage = Some(usage);
                session.updated = now();
            }
        })
    }

    pub fn storage(
        &mut self,
        id: &str,
        directory: Option<&Path>,
        worktree: bool,
    ) -> std::io::Result<()> {
        let isolated = directory.filter(|_| worktree).map(Path::to_path_buf);

        let directory = directory.map(Path::to_path_buf);

        let Some(mut session) = self.sessions.get(id).cloned() else {
            return Ok(());
        };

        if session.isolated == isolated && session.directory == directory {
            return Ok(());
        }

        let shared = self.media_root.clone().or_else(|| {
            self.path
                .as_ref()
                .filter(|path| session_catalog(path))
                .and_then(|path| path.parent()?.parent()?.parent())
                .map(crate::media_root_at)
        });

        let channel = session.channel.as_deref().unwrap_or("tui");

        if let Some(shared) = shared {
            let source = session
                .directory
                .as_ref()
                .or(session.isolated.as_ref())
                .map(|path| path.join(crate::worktree::media_path(path, channel)))
                .unwrap_or_else(|| shared.clone());

            let destination = directory
                .as_ref()
                .map(|path| crate::worktree::media(path, channel))
                .transpose()?
                .unwrap_or(shared);

            for message in session
                .messages
                .iter_mut()
                .chain(session.queued.iter_mut())
                .chain(session.inflight.iter_mut())
                .chain(session.compacted_context.iter_mut().flatten())
                .chain(session.original.iter_mut())
            {
                message.content = crate::media::archive(
                    std::mem::take(&mut message.content),
                    &source,
                    &destination,
                )?;
            }
        }

        if !worktree
            && let Some(directory) = &directory
            && let Some(home) = self
                .path
                .as_ref()
                .filter(|path| session_catalog(path))
                .and_then(|path| path.parent()?.parent()?.parent())
        {
            let content = session
                .messages
                .iter()
                .chain(session.queued.iter())
                .chain(session.inflight.iter())
                .chain(session.compacted_context.iter().flatten())
                .chain(session.original.iter())
                .flat_map(|message| message.content.clone())
                .collect::<Vec<_>>();

            crate::storage::attachments(home, directory, channel, &content)
                .map_err(std::io::Error::other)?;
        }

        session.isolated = isolated;

        session.directory = directory;

        self.change(|store| {
            store.sessions.insert(id.into(), session);
        })
    }

    pub fn set_workspace(&mut self, id: &str, workspace: Option<&str>) -> std::io::Result<()> {
        if workspace.is_some_and(|workspace| workspace.trim().is_empty() || workspace.len() > 4096)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Workspace path is invalid.",
            ));
        }

        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        if self
            .sessions
            .get(id)
            .is_some_and(|session| session.inflight.is_some() || session.status == "working")
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "A working session cannot change its workspace.",
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.workspace = workspace.map(str::to_owned);
                session.updated = now();
            }
        })
    }

    pub fn fork(&mut self, source: &str, target: &str) -> std::io::Result<()> {
        if !valid(target) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Session ID must contain lowercase letters, digits, or hyphens.",
            ));
        }

        if self.sessions.contains_key(target) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Session already exists.",
            ));
        }

        let source = self.sessions.get(source).cloned().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Source session was not found.")
        })?;

        if is_schedule_session(target) || is_task_session(target) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, RESERVED));
        }

        if self.user_session_count() >= LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Session capacity is full.",
            ));
        }

        let now = now();

        let target = target.to_owned();

        self.change(|store| {
            let messages = source
                .messages
                .into_iter()
                .map(|mut message| {
                    message.session = target.clone();
                    message
                })
                .collect();

            let compacted_context = source.compacted_context.map(|messages| {
                messages
                    .into_iter()
                    .map(|mut message| {
                        message.session = target.clone();
                        message
                    })
                    .collect()
            });

            store.sessions.insert(
                target.clone(),
                Session {
                    id: target,
                    kind: SessionKind::Conversation,
                    context: None,
                    source: source.source,
                    model: source.model,
                    pinned: source.pinned,
                    scheduled: false,
                    origin: None,
                    workspace: source.workspace,
                    isolated: None,
                    directory: None,
                    archived: false,
                    channel: source.channel,
                    chat: source.chat,
                    thread: source.thread,
                    private: source.private,
                    messages,
                    original: None,
                    reference: None,
                    commands: source.commands,
                    references: source.references,
                    compacted_through: source.compacted_through,
                    compacted_context,
                    context_usage: source.context_usage,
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
                },
            );
        })
    }

    /// Archives a copy of the conversation ID as ARCHIVE and empties the original, in one save.
    pub(crate) fn restart_session(&mut self, id: &str, archive: &str) -> std::io::Result<()> {
        self.atomic(|store| {
            store.keep_references(id)?;
            store.fork(id, archive)?;
            store.archive_session(archive, true)?;
            store.clear_history(id)?;

            // A cancelled reply is over by now, and its status would drop the next message.
            store.set_status(id, "idle")
        })
    }

    /// Moves the oldest uncertain deliveries to the dead letters, with stopped receipts, so
    /// NEEDED more fit in the outbox, and a channel that keeps failing cannot block every later
    /// reply. It moves none unless that frees enough room. An uncertain delivery only waits for a
    /// person to retry it by hand; one a reply is still streaming into stays, so the reply can
    /// still edit it.
    pub(crate) fn make_room(&mut self, needed: usize) -> std::io::Result<()> {
        let excess = (self.outbox.len() + needed).saturating_sub(LIMIT);

        if excess == 0 {
            return Ok(());
        }

        let streaming = self
            .sessions
            .values()
            .filter_map(|session| session.stream_delivery.as_deref())
            .collect::<BTreeSet<_>>();

        let mut uncertain = self
            .outbox
            .iter()
            .filter(|delivery| delivery.status == DeliveryStatus::Uncertain)
            .filter(|delivery| !streaming.contains(delivery.id.as_str()))
            .map(|delivery| (delivery.updated, delivery.id.clone()))
            .collect::<Vec<_>>();

        if uncertain.len() < excess {
            return Ok(());
        }

        uncertain.sort();

        let stale = uncertain.into_iter().take(excess).map(|(_, id)| id).collect::<BTreeSet<_>>();

        self.change(|store| {
            let (dead, kept) = std::mem::take(&mut store.outbox)
                .into_iter()
                .partition::<Vec<_>, _>(|delivery| stale.contains(&delivery.id));

            store.outbox = kept;

            for delivery in dead {
                store.receipt(&delivery.id, Receipt::Stopped);
                store.dead.push(delivery);
            }

            if store.dead.len() > LIMIT {
                store.dead.drain(..store.dead.len() - LIMIT);
            }
        })
    }

    pub fn remove(&mut self, id: &str) -> std::io::Result<()> {
        if self
            .tasks
            .values()
            .any(|task| (task.id == id || task.origin.session == id) && task.protected())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Resolve retained task work or pending results before deleting their conversation.",
            ));
        }

        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        if self
            .sessions
            .get(id)
            .is_some_and(|session| session.status == "working" || session.inflight.is_some())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Session is working, so cancel it and wait before deleting it.",
            ));
        }

        self.change(|store| {
            store.sessions.remove(id);
        })
    }

    pub fn remove_deep(&mut self, id: &str) -> std::io::Result<()> {
        self.remove(id)?;

        let Some(path) = self.path.as_deref().filter(|path| session_catalog(path)) else {
            return Ok(());
        };

        let records = path.parent().expect("catalog has parent").join("records");

        remove_session_records(&records, id)
    }

    pub fn purge(
        &mut self,
        sessions: bool,
        deliveries: bool,
    ) -> std::io::Result<(Vec<String>, usize)> {
        if sessions
            && self
                .sessions
                .values()
                .any(|session| session.status == "working" || session.inflight.is_some())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "A session is working, so cancel it and wait before purging sessions.",
            ));
        }

        let session_ids =
            if sessions { self.sessions.keys().cloned().collect() } else { Vec::new() };

        let delivery_count = if deliveries { self.outbox.len() + self.dead.len() } else { 0 };

        if session_ids.is_empty() && delivery_count == 0 {
            return Ok((session_ids, delivery_count));
        }

        self.change(|store| {
            if sessions {
                store.sessions.clear();
            }

            if deliveries {
                let ids: Vec<_> = store.outbox.iter().map(|delivery| delivery.id.clone()).collect();

                for id in ids {
                    store.receipt(&id, Receipt::Stopped);
                }

                store.outbox.clear();
                store.dead.clear();
            }
        })?;

        Ok((session_ids, delivery_count))
    }
}
