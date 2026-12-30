//! Tabs in the background: each keeps its engine and its own view, and a pump forwards what
//! the engine sends, so replies and approvals keep arriving while another tab is shown.

use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot};

use super::*;

/// What a background engine sent, tagged with its tab.
pub(super) enum Incoming {
    Output(String),
    /// The engine's output closed, so it stopped.
    Ended,
    Session(SessionView),
    Engine(crate::EngineEvent),
}

/// The receiving half of an engine, which the pump owns while its tab is in the background.
pub(super) struct Receivers {
    output_rx: tokio::io::DuplexStream,
    decoder: super::decode::Decoder,
    session_rx: mpsc::UnboundedReceiver<SessionView>,
    engine_event_rx: mpsc::UnboundedReceiver<crate::EngineEvent>,
}

/// A tab in the background.
pub(super) struct Parked {
    pub id: u64,
    /// Its view; only the per-session fields matter, the rest are the window's.
    pub app: Box<App>,
    pub live: Rest,
    stop: oneshot::Sender<()>,
    pump: tokio::task::JoinHandle<Receivers>,
}

/// An engine without its receivers.
pub(super) struct Rest {
    pub command_tx: tokio::io::DuplexStream,
    interrupt_tx: mpsc::UnboundedSender<()>,
    wake_tx: mpsc::UnboundedSender<()>,
    pub engine: tokio::task::JoinHandle<Result<()>>,
    pub engine_finished: bool,
    session_events_open: bool,
    engine_events_open: bool,
}

impl Parked {
    /// Sends LIVE's engine to the background as tab ID, with APP's view.
    pub(super) fn park(
        id: u64,
        app: Box<App>,
        live: Live,
        tx: mpsc::UnboundedSender<(u64, Incoming)>,
    ) -> Self {
        let receivers = Receivers {
            output_rx: live.output_rx,
            decoder: live.decoder,
            session_rx: live.session_rx,
            engine_event_rx: live.engine_event_rx,
        };

        let rest = Rest {
            command_tx: live.command_tx,
            interrupt_tx: live.interrupt_tx,
            wake_tx: live.wake_tx,
            engine: live.engine,
            engine_finished: live.engine_finished,
            session_events_open: live.session_events_open,
            engine_events_open: live.engine_events_open,
        };

        let (stop, stopped) = oneshot::channel();
        let pump = tokio::spawn(pump(id, receivers, tx, stopped));

        Self { id, app, live: rest, stop, pump }
    }

    /// Brings the engine back from the background, with its view.
    ///
    /// Events the pump already forwarded stay in the shared channel, so the caller applies
    /// them to this view before showing it.
    pub(super) async fn resume(self) -> (Box<App>, Live) {
        let _ = self.stop.send(());

        let receivers = self.pump.await.expect("the tab pump never panics");
        let rest = self.live;

        let live = Live {
            command_tx: rest.command_tx,
            output_rx: receivers.output_rx,
            decoder: receivers.decoder,
            session_rx: receivers.session_rx,
            engine_event_rx: receivers.engine_event_rx,
            interrupt_tx: rest.interrupt_tx,
            wake_tx: rest.wake_tx,
            engine: rest.engine,
            engine_finished: rest.engine_finished,
            session_events_open: rest.session_events_open,
            engine_events_open: rest.engine_events_open,
            // A stopped engine starts again once its tab is shown.
            reconnect_at: rest.engine_finished.then(tokio::time::Instant::now),
        };

        (self.app, live)
    }
}

async fn pump(
    id: u64,
    mut receivers: Receivers,
    tx: mpsc::UnboundedSender<(u64, Incoming)>,
    mut stop: oneshot::Receiver<()>,
) -> Receivers {
    let mut buffer = [0_u8; 4096];
    let (mut output, mut sessions, mut events) = (true, true, true);

    loop {
        // Each receive is cancel safe, so stopping never loses what the engine sent.
        let incoming = tokio::select! {
            biased;

            _ = &mut stop => break,

            read = receivers.output_rx.read(&mut buffer), if output => match read {
                Ok(0) | Err(_) => {
                    output = false;
                    Incoming::Ended
                }

                Ok(count) => Incoming::Output(receivers.decoder.text(&buffer[..count])),
            },

            session = receivers.session_rx.recv(), if sessions => match session {
                Some(session) => Incoming::Session(session),

                None => {
                    sessions = false;
                    continue;
                }
            },

            event = receivers.engine_event_rx.recv(), if events => match event {
                Some(event) => Incoming::Engine(event),

                None => {
                    events = false;
                    continue;
                }
            },

            else => {
                let _ = (&mut stop).await;
                break;
            }
        };

        if tx.send((id, incoming)).is_err() {
            break;
        }
    }

    receivers
}

impl App {
    /// A view for another session in this window: the window's settings, nothing of this
    /// session's.
    pub(super) fn sibling(&self) -> Self {
        Self {
            status: "Ready".into(),
            model_available: self.model_available,
            default_workspace: self.default_workspace.clone(),
            name: self.name.clone(),
            typewriter: self.typewriter,
            theme_enabled: self.theme_enabled,
            hyperlinks: self.hyperlinks,
            generation_message: random_generation_message(),
            statusline_started: Some(Instant::now()),
            ..Self::default()
        }
    }

    /// Swaps everything that belongs to one session with OTHER, keeping the window's own state,
    /// such as history, settings, and the pointer, where it is.
    pub(super) fn exchange(&mut self, other: &mut Self) {
        macro_rules! swap {
            ($($field:ident),* $(,)?) => {
                $(std::mem::swap(&mut self.$field, &mut other.$field);)*
            };
        }

        swap!(
            transcript,
            transcript_trimmed,
            draft,
            transcript_generation,
            transcript_layout,
            reusable_layout,
            reveal_queue,
            reveal_bytes,
            reveal_waiting,
            input,
            cursor,
            attachments,
            history_index,
            history_draft,
            transcript_scroll,
            input_scroll,
            input_cursor_needs_visibility,
            command_selection,
            approval_selection,
            status,
            session,
            model,
            completed_system_messages,
            pending_snapshot_messages,
            queue,
            session_revision,
            context_usage,
            workspace,
            generation_active,
            compaction_active,
            session_working,
            running_command,
            generation_started,
            compaction_started,
            generation_message,
            compaction_message,
            interrupt_requested,
            reply_pending,
            reply_system,
            approval_reply_pending,
            pending_model,
            pending_workspace,
            pending_clear,
            context_output,
            pending_interactions,
            completed_interactions,
            interaction_sequence,
            reconnect,
            dismissed_approvals,
            issued,
            approvals_seen,
            unsaved,
            engine_unreachable,
            interrupted_at,
            unread,
            waiting,
        );
    }

    /// The tab's mark: what its session is doing, and what arrived while it was hidden.
    pub(super) fn mark(&self) -> tabs::Mark {
        if self.waiting {
            tabs::Mark::Approval
        } else if self.generation_active || self.compaction_active || self.session_working {
            tabs::Mark::Working
        } else if self.unread {
            tabs::Mark::Reply
        } else {
            tabs::Mark::Idle
        }
    }
}

/// Opens SESSION in the background as tab ID, with its own engine.
#[allow(clippy::too_many_arguments)]
async fn open<C, F>(
    id: u64,
    session: &str,
    window: &App,
    home: &str,
    plugin: &str,
    model: &str,
    host: C,
    tx: mpsc::UnboundedSender<(u64, Incoming)>,
) -> krabb_core::Result<Parked>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy + Send + Sync + 'static,
    F: std::future::Future<Output = krabb_core::Result<serde_json::Value>> + Send + 'static,
{
    let ensure = serde_json::json!({"id": session, "model": model});

    host(home.to_owned(), "session.ensure".into(), ensure).await?;

    let view = load_session(home, session, host).await?;
    let mut app = window.sibling();

    app.transcript = render_messages(&view.messages, &window.name);
    app.session = view.id;
    app.model = display_model(&view.model, window.model_available);
    app.context_usage = view.context_usage;
    app.workspace = view.workspace.unwrap_or_else(|| window.default_workspace.clone());
    app.session_working = view.working;
    app.dismiss_approvals();

    let live = Live::new(spawn_engine(home, plugin, model, &app.session, host));

    Ok(Parked::park(id, Box::new(app), live, tx))
}

/// Applies INCOMING to VIEW, a tab in the background with the number NUMBER, and tells WINDOW,
/// the tab shown, when it waits for an approval.
async fn apply<C, F>(
    home: &str,
    host: C,
    window: &mut App,
    number: usize,
    view: &mut App,
    finished: &mut bool,
    incoming: Incoming,
) where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
{
    match incoming {
        // Only assistant text marks a reply; output also carries the engine's prompt.
        Incoming::Output(text) => {
            view.engine_ready();

            let interactions = view.push_assistant_output(text);

            persist_interactions(home, view, interactions, host).await;
        }

        Incoming::Ended => {
            *finished = true;
            view.generation_active = false;
            view.compaction_active = false;
            view.reply_pending = false;
        }

        Incoming::Session(session) => view.apply_session(session),

        Incoming::Engine(event) => {
            if matches!(event, crate::EngineEvent::Approval { .. }) {
                let name = session_display_name(&view.session);

                view.waiting = true;
                window.push_control_notice(&format!(
                    "Tab {number} ({name}) waits for an approval. Switch to it with `/tab {number}`."
                ));
            }

            if matches!(event, crate::EngineEvent::AssistantText(_)) {
                view.unread = true;
            }

            let interactions = view.apply_engine_event(event);

            persist_interactions(home, view, interactions, host).await;
            persist_pending(home, view, host).await;
        }
    }

    // Nobody watches a hidden tab type, and a waiting reveal would hold back its refreshes.
    view.reveal_all();
}

/// The open tabs; the one shown lives in the loop's `App` and engine, the others here.
pub(super) struct Tabs {
    /// `None` marks the tab shown.
    slots: Vec<Option<Parked>>,
    pub current: usize,
    current_id: u64,
    next_id: u64,
    tx: mpsc::UnboundedSender<(u64, Incoming)>,
}

impl Tabs {
    pub(super) fn new(tx: mpsc::UnboundedSender<(u64, Incoming)>) -> Self {
        Self { slots: vec![None], current: 0, current_id: 0, next_id: 1, tx }
    }

    fn view<'a>(&'a self, index: usize, app: &'a App) -> &'a App {
        self.slots[index].as_ref().map_or(app, |parked| &parked.app)
    }

    pub(super) fn labels(&self, app: &App) -> Vec<tabs::Label> {
        (0..self.slots.len())
            .map(|index| {
                let view = self.view(index, app);

                tabs::Label {
                    name: session_display_name(&view.session).to_owned(),
                    mark: view.mark(),
                }
            })
            .collect()
    }

    pub(super) fn saved(&self, app: &App) -> tabs::Saved {
        let sessions =
            (0..self.slots.len()).map(|index| self.view(index, app).session.clone()).collect();

        tabs::Saved { sessions, current: self.current }
    }

    /// Opens the other tabs SAVED lists, around the session APP already shows.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn restore<C, F>(
        &mut self,
        saved: tabs::Saved,
        app: &App,
        home: &str,
        plugin: &str,
        model: &str,
        host: C,
    ) where
        C: Fn(String, String, serde_json::Value) -> F + Copy + Send + Sync + 'static,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>> + Send + 'static,
    {
        let mut slots = Vec::new();
        let mut current = None;

        let mut seen = std::collections::HashSet::new();

        for session in saved.sessions.iter().take(tabs::LIMIT) {
            if !seen.insert(session.clone()) {
                continue;
            }

            if *session == app.session {
                current = Some(slots.len());
                slots.push(None);
                continue;
            }

            // A session deleted or archived since then no longer opens; opening would make it
            // again.
            let found =
                host(home.to_owned(), "session.get".into(), serde_json::json!({"id": session}))
                    .await;

            if !found.is_ok_and(|value| value.is_object() && value["archived"] != true) {
                continue;
            }

            let id = self.next_id;

            if let Ok(parked) =
                open(id, session, app, home, plugin, model, host, self.tx.clone()).await
            {
                self.next_id += 1;
                slots.push(Some(parked));
            }
        }

        let current = current.unwrap_or_else(|| {
            slots.insert(0, None);
            0
        });

        slots.truncate(tabs::LIMIT);
        self.current = current.min(slots.len() - 1);
        self.slots = slots;
    }

    /// Carries out REQUEST; a failure shows in APP's status line.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn carry_out<C, F>(
        &mut self,
        request: tabs::Request,
        app: &mut App,
        live: &mut Live,
        rx: &mut mpsc::UnboundedReceiver<(u64, Incoming)>,
        home: &str,
        plugin: &str,
        model: &str,
        host: C,
    ) where
        C: Fn(String, String, serde_json::Value) -> F + Copy + Send + Sync + 'static,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>> + Send + 'static,
    {
        let count = self.slots.len();

        match request {
            tabs::Request::Go(index) if index < count => {
                self.show(index, app, live, rx, home, host).await
            }

            tabs::Request::Go(index) => app.status = format!("There is no tab {index}."),

            tabs::Request::Next => {
                self.show((self.current + 1) % count, app, live, rx, home, host).await;
            }

            tabs::Request::Previous => {
                self.show((self.current + count - 1) % count, app, live, rx, home, host).await;
            }

            tabs::Request::Named(name) => {
                let found = (0..count).find(|index| {
                    let session = &self.view(*index, app).session;

                    *session == name || session_display_name(session) == name
                });

                match found {
                    Some(index) => self.show(index, app, live, rx, home, host).await,
                    None => app.status = format!("No tab shows {name}."),
                }
            }

            tabs::Request::New(name) => {
                let session = name.unwrap_or_else(fresh_session);

                if let Some(index) =
                    (0..count).find(|index| self.view(*index, app).session == session)
                {
                    return self.show(index, app, live, rx, home, host).await;
                }

                if count >= tabs::LIMIT {
                    app.status = format!("Close a tab first; {} is the most.", tabs::LIMIT);
                    return;
                }

                let id = self.next_id;

                match open(id, &session, app, home, plugin, model, host, self.tx.clone()).await {
                    Ok(parked) => {
                        self.next_id += 1;
                        self.slots.push(Some(parked));
                        self.show(count, app, live, rx, home, host).await;
                    }

                    Err(error) => app.status = format!("Could not open {session}: {error}"),
                }
            }

            tabs::Request::Close(index) => {
                let index = index.unwrap_or(self.current);

                if index >= count {
                    app.status = format!("There is no tab {index}.");
                } else if count == 1 {
                    app.status = "This is the last tab; `/quit` leaves the TUI.".into();
                } else {
                    self.close(index, app, live, rx, home, host).await;
                }
            }
        }
    }

    /// Shows tab INDEX and sends the one shown to the background.
    async fn show<C, F>(
        &mut self,
        index: usize,
        app: &mut App,
        live: &mut Live,
        rx: &mut mpsc::UnboundedReceiver<(u64, Incoming)>,
        home: &str,
        host: C,
    ) where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        if index == self.current {
            return;
        }

        let Some(target) = self.slots[index].take() else {
            return;
        };

        let target_id = target.id;
        let (mut view, mut target_live) = target.resume().await;

        // What the pump forwarded before it stopped still waits in the channel.
        while let Ok((id, incoming)) = rx.try_recv() {
            if id == target_id {
                apply(
                    home,
                    host,
                    app,
                    index,
                    &mut view,
                    &mut target_live.engine_finished,
                    incoming,
                )
                .await;
            } else {
                self.route(id, incoming, app, home, host).await;
            }
        }

        if target_live.engine_finished && target_live.reconnect_at.is_none() {
            target_live.reconnect_at = Some(tokio::time::Instant::now());
        }

        // A reply that arrived while the tab was hidden shows at once, not typed out again.
        app.reveal_all();
        app.exchange(&mut view);
        std::mem::swap(live, &mut target_live);

        app.unread = false;
        app.waiting = false;
        app.pointer.selection = None;

        self.slots[self.current] =
            Some(Parked::park(self.current_id, view, target_live, self.tx.clone()));
        self.current = index;
        self.current_id = target_id;
    }

    /// Closes tab INDEX; its session's work goes on in the daemon.
    async fn close<C, F>(
        &mut self,
        index: usize,
        app: &mut App,
        live: &mut Live,
        rx: &mut mpsc::UnboundedReceiver<(u64, Incoming)>,
        home: &str,
        host: C,
    ) where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        if index == self.current {
            let neighbor = if index + 1 < self.slots.len() { index + 1 } else { index - 1 };

            self.show(neighbor, app, live, rx, home, host).await;
        }

        let Some(parked) = self.slots.remove(index) else {
            return;
        };

        if index < self.current {
            self.current -= 1;
        }

        let id = parked.id;
        let (mut view, mut live) = parked.resume().await;

        self.drain(id, rx, app, &mut view, &mut live.engine_finished, home, host).await;
        flush(home, &mut view, host).await;
        release(live);
    }

    /// Applies what the pump of tab ID forwarded before it stopped to VIEW, and the rest of the
    /// waiting events to their tabs.
    #[allow(clippy::too_many_arguments)]
    async fn drain<C, F>(
        &mut self,
        id: u64,
        rx: &mut mpsc::UnboundedReceiver<(u64, Incoming)>,
        app: &mut App,
        view: &mut App,
        finished: &mut bool,
        home: &str,
        host: C,
    ) where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        while let Ok((from, incoming)) = rx.try_recv() {
            if from == id {
                apply(home, host, app, self.current, view, finished, incoming).await;
            } else {
                self.route(from, incoming, app, home, host).await;
            }
        }
    }

    /// Closes any other tab that shows the session APP shows, as after `/session switch`
    /// there; returns whether one closed.
    pub(super) async fn dedupe<C, F>(
        &mut self,
        app: &mut App,
        live: &mut Live,
        rx: &mut mpsc::UnboundedReceiver<(u64, Incoming)>,
        home: &str,
        host: C,
    ) -> bool
    where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        let mut closed = false;

        // The shown tab stays; any other tab on its session, or on one an earlier tab shows,
        // closes.
        while let Some(index) = (0..self.slots.len()).find(|index| {
            let session = &self.view(*index, app).session;

            *index != self.current
                && (*session == app.session
                    || (0..*index).any(|earlier| self.view(earlier, app).session == *session))
        }) {
            self.close(index, app, live, rx, home, host).await;
            closed = true;
        }

        closed
    }

    /// Checks each background tab's session, as the shown one does every second; returns
    /// whether a mark changed.
    pub(super) async fn poll<C, F>(&mut self, home: &str, host: C) -> bool
    where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        let mut changed = false;

        for parked in self.slots.iter_mut().flatten() {
            if parked.app.generation_active || parked.app.compaction_active {
                continue;
            }

            let view = &mut parked.app;
            let session = view.session.clone();
            let before = view.mark();

            let known = view
                .session_revision
                .as_ref()
                .filter(|(id, _)| *id == session)
                .map(|(_, revision)| revision.clone());

            if let Ok(Some((snapshot, revision))) = poll_session(home, &session, known, host).await
            {
                let startable = !snapshot.working && !snapshot.queue.is_empty();

                if view.refresh_session(snapshot) {
                    view.session_revision = revision.map(|revision| (session, revision));
                }

                if startable {
                    let _ = parked.live.wake_tx.send(());
                }
            }

            retry_unsaved(home, view, host).await;
            changed |= view.mark() != before;
        }

        changed
    }

    /// Applies INCOMING to the background tab ID; returns whether its mark changed.
    pub(super) async fn route<C, F>(
        &mut self,
        id: u64,
        incoming: Incoming,
        app: &mut App,
        home: &str,
        host: C,
    ) -> bool
    where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        // A tab closed since then has nothing left to show the event in.
        let Some(index) =
            self.slots.iter().position(|slot| slot.as_ref().is_some_and(|parked| parked.id == id))
        else {
            return false;
        };

        let parked = self.slots[index].as_mut().expect("the slot holds a tab");
        let before = parked.app.mark();

        apply(home, host, app, index, &mut parked.app, &mut parked.live.engine_finished, incoming)
            .await;

        parked.app.mark() != before
    }

    /// Stops every background engine as the TUI quits; their sessions' work goes on.
    pub(super) async fn quit<C, F>(
        mut self,
        app: &mut App,
        rx: &mut mpsc::UnboundedReceiver<(u64, Incoming)>,
        home: &str,
        host: C,
    ) where
        C: Fn(String, String, serde_json::Value) -> F + Copy,
        F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
    {
        let slots = std::mem::take(&mut self.slots);
        let mut resumed = Vec::new();

        for parked in slots.into_iter().flatten() {
            let id = parked.id;

            resumed.push((id, parked.resume().await));
        }

        // Every pump has stopped, so what remains in the channel is all they forwarded.
        while let Ok((from, incoming)) = rx.try_recv() {
            if let Some((_, (view, live))) = resumed.iter_mut().find(|(id, _)| *id == from) {
                apply(home, host, app, 0, view, &mut live.engine_finished, incoming).await;
            }
        }

        for (_, (mut view, live)) in resumed {
            flush(home, &mut view, host).await;
            release(live);
        }
    }
}

/// Saves what VIEW still holds unsaved, as the shown tab does when the TUI quits.
async fn flush<C, F>(home: &str, view: &mut App, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = krabb_core::Result<serde_json::Value>>,
{
    for (mut unsaved, _) in std::mem::take(&mut view.unsaved) {
        let _ = save(home, &mut unsaved, None, host).await;
    }

    drop(crate::attachments::Cleanup(&view.attachments));
}

/// A new session's ID for a new tab, such as `tui-3f9a2c`.
fn fresh_session() -> String {
    let mut random = [0_u8; 3];
    let _ = getrandom::fill(&mut random);

    crate::tui_session_id(&random.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

/// Tells LIVE's engine to stop and lets it finish on its own, without waiting here.
fn release(mut live: Live) {
    tokio::spawn(async move {
        let _ = live.command_tx.write_all(b"/quit\n").await;

        // The receivers stay open until it stops, so it never fails on a closed channel.
        let mut sink = Vec::new();
        let _ = timeout(Duration::from_secs(30), live.output_rx.read_to_end(&mut sink)).await;
        let _ = timeout(Duration::from_secs(5), &mut live.engine).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        crate::offline::control(&home, &method, params).await
    }

    struct Window {
        root: PathBuf,
        home: String,
        app: App,
        live: Live,
        tabs: Tabs,
        rx: mpsc::UnboundedReceiver<(u64, Incoming)>,
    }

    impl Window {
        async fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("krabb-tui-tabs-{name}-{}", std::process::id()));

            let _ = std::fs::remove_dir_all(&root);
            let home = root.to_string_lossy().into_owned();
            let ensure = serde_json::json!({"id": "tui-main", "model": "model"});

            crate::offline::control(&home, "session.ensure", ensure).await.unwrap();

            let app = App {
                session: "tui-main".into(),
                name: "Krabb".into(),
                input: "draft one".chars().collect(),
                cursor: 9,
                ..App::default()
            };

            let live = Live::new(spawn_engine(&home, "codex", "model", "tui-main", host));
            let (tx, rx) = mpsc::unbounded_channel();

            Self { root, home, app, live, tabs: Tabs::new(tx), rx }
        }

        async fn ask(&mut self, request: tabs::Request) {
            let Self { home, app, live, tabs, rx, .. } = self;

            tabs.carry_out(request, app, live, rx, home, "codex", "model", host).await;
        }

        async fn close(self) {
            let Self { root, home, mut app, live, tabs, mut rx } = self;

            tabs.quit(&mut app, &mut rx, &home, host).await;
            release(live);

            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[tokio::test]
    async fn tabs_open_switch_and_close_keeping_each_input() {
        let mut window = Window::new("switch").await;

        window.ask(tabs::Request::New(Some("tui-work".into()))).await;

        assert_eq!(window.tabs.current, 1);
        assert_eq!(window.app.session, "tui-work");
        assert!(window.app.input.is_empty());

        window.app.input = "draft two".chars().collect();
        window.ask(tabs::Request::Go(0)).await;

        assert_eq!(window.app.session, "tui-main");
        assert_eq!(window.app.input.iter().collect::<String>(), "draft one");

        window.ask(tabs::Request::Next).await;

        assert_eq!(window.app.input.iter().collect::<String>(), "draft two");

        window.ask(tabs::Request::Named("main".into())).await;

        assert_eq!(window.tabs.current, 0);

        let saved = window.tabs.saved(&window.app);

        assert_eq!(saved.sessions, ["tui-main", "tui-work"]);
        assert_eq!(saved.current, 0);

        window.ask(tabs::Request::Close(None)).await;

        assert_eq!(window.tabs.labels(&window.app).len(), 1);
        assert_eq!(window.app.session, "tui-work");

        window.ask(tabs::Request::Close(None)).await;

        assert!(window.app.status.contains("last tab"), "{}", window.app.status);

        window.close().await;
    }

    #[tokio::test]
    async fn no_more_than_ten_tabs_open() {
        let mut window = Window::new("limit").await;

        for index in 1..tabs::LIMIT {
            window.ask(tabs::Request::New(Some(format!("tui-tab{index}")))).await;
        }

        assert_eq!(window.tabs.labels(&window.app).len(), tabs::LIMIT);

        window.ask(tabs::Request::New(Some("tui-extra".into()))).await;

        assert_eq!(window.tabs.labels(&window.app).len(), tabs::LIMIT);
        assert!(window.app.status.contains("Close a tab"), "{}", window.app.status);

        window.ask(tabs::Request::Go(42)).await;

        assert!(window.app.status.contains("no tab 42"), "{}", window.app.status);

        window.close().await;
    }

    #[tokio::test]
    async fn a_background_approval_marks_its_tab_and_tells_the_one_shown() {
        let mut window = Window::new("approval").await;

        window.ask(tabs::Request::New(Some("tui-work".into()))).await;
        window.ask(tabs::Request::Go(0)).await;

        let approval = crate::EngineEvent::Approval {
            id: "approval-1".into(),
            summary: "Run make".into(),
            notice: "Approve running make?".into(),
            life: crate::APPROVAL_LIFE,
        };

        let changed = window
            .tabs
            .route(1, Incoming::Engine(approval), &mut window.app, &window.home, host)
            .await;

        assert!(changed);
        assert_eq!(window.tabs.labels(&window.app)[1].mark, tabs::Mark::Approval);
        assert!(window.app.transcript.contains("/tab 1"), "{}", window.app.transcript);

        let reply = Incoming::Output("A reply\n".into());

        assert!(!window.tabs.route(1, reply, &mut window.app, &window.home, host).await);

        window.ask(tabs::Request::Go(1)).await;

        assert_eq!(window.tabs.labels(&window.app)[1].mark, tabs::Mark::Idle);
        assert!(window.app.issued.contains_key("approval-1"));

        window.close().await;
    }

    #[tokio::test]
    async fn saved_tabs_reopen_around_the_session_shown() {
        let mut window = Window::new("restore").await;
        let ensure = serde_json::json!({"id": "tui-work", "model": "model"});

        crate::offline::control(&window.home, "session.ensure", ensure).await.unwrap();
        let saved = tabs::Saved {
            sessions: vec![
                "tui-work".into(),
                "tui-main".into(),
                "tui-gone".into(),
                "tui-work".into(),
            ],
            current: 1,
        };

        let Window { home, app, tabs, .. } = &mut window;

        tabs.restore(saved, app, home, "codex", "model", host).await;

        let names =
            window.tabs.labels(&window.app).into_iter().map(|label| label.name).collect::<Vec<_>>();

        assert_eq!(names, ["work", "main"]);
        assert_eq!(window.tabs.current, 1);

        window.close().await;
    }

    #[tokio::test]
    async fn keys_and_tab_commands_ask_for_tabs() {
        let mut app = App { input: "/tab next".chars().collect(), cursor: 9, ..App::default() };
        let (mut command_tx, _command_rx) = tokio::io::duplex(1024);

        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.tab_request.take(), Some(tabs::Request::Next));
        assert!(app.input.is_empty());

        for (code, modifiers, request) in [
            (KeyCode::Char('t'), KeyModifiers::CONTROL, tabs::Request::New(None)),
            (KeyCode::Char('w'), KeyModifiers::CONTROL, tabs::Request::Close(None)),
            (KeyCode::PageUp, KeyModifiers::CONTROL, tabs::Request::Previous),
            (KeyCode::PageDown, KeyModifiers::CONTROL, tabs::Request::Next),
            (KeyCode::Char('3'), KeyModifiers::ALT, tabs::Request::Go(3)),
        ] {
            let key = Event::Key(KeyEvent::new(code, modifiers));

            handle_event(key, &mut app, &mut command_tx, false).await.unwrap();

            assert_eq!(app.tab_request.take(), Some(request));
        }

        let page = Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));

        handle_event(page, &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.tab_request, None);
    }

    #[tokio::test]
    async fn a_tab_switched_to_a_session_open_elsewhere_closes_the_other() {
        let mut window = Window::new("dedupe").await;

        window.ask(tabs::Request::New(Some("tui-work".into()))).await;
        window.ask(tabs::Request::Go(0)).await;

        // As after `/session switch work` in the tab shown.
        window.app.session = "tui-work".into();

        let Window { home, app, live, tabs, rx, .. } = &mut window;

        assert!(tabs.dedupe(app, live, rx, home, host).await);
        assert_eq!(tabs.labels(app).len(), 1);
        assert_eq!(window.app.session, "tui-work");

        // The shown tab later in the bar keeps its place when an earlier tab has its session.
        window.ask(tabs::Request::New(Some("tui-other".into()))).await;
        window.app.session = "tui-work".into();

        let Window { home, app, live, tabs, rx, .. } = &mut window;

        assert!(tabs.dedupe(app, live, rx, home, host).await);
        assert_eq!(tabs.labels(app).len(), 1);
        assert_eq!(tabs.current, 0);

        window.close().await;
    }

    #[tokio::test]
    async fn tab_commands_run_past_the_command_picker() {
        let mut app = App {
            input: "/tab new".chars().collect(),
            cursor: 8,
            command_options: TUI_COMMANDS.to_vec(),
            ..App::default()
        };

        let (mut command_tx, _command_rx) = tokio::io::duplex(1024);
        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();

        assert_eq!(app.tab_request, Some(tabs::Request::New(None)));
    }

    #[test]
    fn exchange_swaps_the_session_and_keeps_the_window() {
        let mut shown = App {
            session: "tui-main".into(),
            transcript: "main".into(),
            history: vec!["earlier".into()],
            name: "Krabb".into(),
            ..App::default()
        };

        let mut other = shown.sibling();

        other.session = "tui-work".into();
        other.transcript = "work".into();
        shown.exchange(&mut other);

        assert_eq!(shown.session, "tui-work");
        assert_eq!(shown.transcript, "work");
        assert_eq!(shown.history, ["earlier"]);
        assert_eq!(other.transcript, "main");
    }

    #[test]
    fn the_bar_shows_only_with_two_tabs_and_a_click_switches() {
        let mut app = App { session: "tui-main".into(), ..App::default() };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 10)).unwrap();

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        assert!(!app.pointer.hits.iter().any(|hit| hit.command.starts_with("/tab")));

        app.tab_labels = vec![
            tabs::Label { name: "main".into(), mark: tabs::Mark::Idle },
            tabs::Label { name: "work".into(), mark: tabs::Mark::Reply },
        ];

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let top = (0..60)
            .map(|column| terminal.backend().buffer()[(column, 0)].symbol().to_owned())
            .collect::<String>();

        assert!(top.starts_with(" 0 main ×   1 work ● ×"), "{top}");
        assert!(app.pointer.hits.iter().any(|hit| hit.command == "/tab 1" && hit.area.y == 0));
    }
}
