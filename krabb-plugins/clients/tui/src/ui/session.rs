//! How the window tracks its session: attachments, approvals, saves, and engine events.

use super::*;

impl App {
    /// Adds attachments for the next message, reporting any that cannot be sent.
    pub(super) fn attach(&mut self, attachments: Vec<crate::attachments::Attachment>) {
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
    pub(super) fn insert_label(&mut self, label: &str) {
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
    pub(super) fn remove_label(&mut self) -> bool {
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
    pub(super) fn referenced(&mut self, line: &str) -> Vec<crate::attachments::Attachment> {
        let (kept, dropped) = std::mem::take(&mut self.attachments)
            .into_iter()
            .partition::<Vec<_>, _>(|item| line.contains(item.label.as_str()));

        dropped.iter().for_each(forget);
        kept
    }

    /// Whether the pointer now hovers a different message or action than the last frame
    /// drew, or holds the button while a selection may grow.
    pub(super) fn hover_changed(&self) -> bool {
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
    pub(super) fn approval_prompts(&mut self) -> Option<Vec<String>> {
        self.approval_prompts_at(Instant::now())
    }

    pub(super) fn approval_prompts_at(&mut self, now: Instant) -> Option<Vec<String>> {
        if !self.generation_active {
            return None;
        }

        let mut requests = Vec::new();

        for id in approval_prompts(&self.transcript)? {
            let Some(life) = self.issued.get(&id).map(|issued| issued.life) else { continue };

            if self.dismissed_approvals.contains(&id) {
                continue;
            }

            let seen = *self.approvals_seen.entry(id.clone()).or_insert(now);

            if now.saturating_duration_since(seen) >= life {
                self.approvals_seen.remove(&id);
                self.dismissed_approvals.insert(id);
            } else {
                requests.push(id);
            }
        }

        (!requests.is_empty()).then_some(requests)
    }

    /// Whether Esc on an empty composer should be ignored, because Krabb is still busy.
    pub(super) fn escape_busy(&self, engine_finished: bool) -> bool {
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
    pub(super) fn keep_unsaved(&mut self, unsaved: Unsaved, attempts: u32) {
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
    pub(super) fn reidentify(&mut self, unsaved: &mut Unsaved) {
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
    pub(super) fn dismiss_approvals(&mut self) {
        if let Some(requests) = approval_prompts(&self.transcript) {
            self.dismissed_approvals.extend(requests);
        }
    }

    /// Drops what the failed engine left in flight, and returns when to start another one.
    pub(super) fn engine_failed(&mut self, error: &str) -> Option<Duration> {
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

    pub(super) fn engine_ready(&mut self) {
        if self.reconnect.ready() {
            self.status = "Ready".into();
            self.push_control_notice(reconnect::RESTORED);
        }
    }

    pub(super) fn begin_compaction(&mut self) {
        self.compaction_active = true;
        self.compaction_started = Some(Instant::now());
        self.compaction_message = random_compaction_message(self.compaction_message);
    }

    pub(super) fn finish_compaction(&mut self) {
        self.compaction_active = false;
        self.compaction_started = None;
    }

    pub(super) fn finish_generation(&mut self, interrupted: bool) {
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

    pub(super) fn take_persistable_interactions(&mut self) -> Vec<SavedInteraction> {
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

    pub(super) fn take_persistable_system_messages(&mut self) -> Vec<SavedSystemMessage> {
        if self.generation_active || self.compaction_active || self.reply_pending {
            return Vec::new();
        }

        let messages = std::mem::take(&mut self.completed_system_messages);

        self.pending_snapshot_messages
            .extend(messages.iter().map(|message| (message.session.clone(), message.id.clone())));

        messages
    }

    pub(super) fn begin_interaction(&mut self, input: &str) {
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
    pub(super) fn mark_user_line_saved(&mut self, line: &str) {
        let interaction = self.pending_interactions.iter_mut().find(|interaction| {
            !interaction.user_message_persisted && interaction.input.trim() == line
        });

        if let Some(interaction) = interaction {
            interaction.user_message_persisted = true;
        }
    }

    pub(super) fn complete_local_interaction(&mut self, output: String) {
        let Some(mut interaction) = self.pending_interactions.pop_back() else {
            return;
        };

        interaction.output = output;
        self.interaction_sequence = self.interaction_sequence.saturating_add(1);
        self.completed_interactions.push(self.saved_interaction(interaction));
    }

    pub(super) fn capture_interaction_output(&mut self, value: &str) -> Vec<SavedInteraction> {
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

    pub(super) fn finish_interactions(&mut self) -> Vec<SavedInteraction> {
        let mut completed = Vec::new();

        while let Some(interaction) = self.pending_interactions.pop_front() {
            self.interaction_sequence = self.interaction_sequence.saturating_add(1);
            completed.push(self.saved_interaction(interaction));
        }

        completed
    }

    pub(super) fn finish_streamed_interactions(&mut self) {
        self.draft = None;
        self.reply_pending = false;
        self.pending_interactions.clear();
        self.completed_interactions.clear();
    }

    pub(super) fn saved_interaction(
        &self,
        mut interaction: PendingInteraction,
    ) -> SavedInteraction {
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
    pub(super) fn apply_session(&mut self, session: SessionView) {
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
    pub(super) fn apply_engine_event(
        &mut self,
        event: crate::EngineEvent,
    ) -> Vec<SavedInteraction> {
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

            // The saved notice reaches the transcript with the conversation.
            crate::EngineEvent::Unanswered(_) => {}

            crate::EngineEvent::SystemNotice(text) => self.push_system(&text),

            // An empty conversation shows this in place of its transcript, where the setup list
            // can take over from it, so nothing is saved.
            crate::EngineEvent::ProviderMissing { provider, notice } => {
                if self.transcript.is_empty() {
                    self.startup_notice = notice;
                } else {
                    self.push_system(&notice);
                }

                self.missing_provider = Some(provider);
            }

            crate::EngineEvent::Approval { id, summary, notice, life } => {
                self.issued.insert(id, Issued { summary, life });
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

    pub(super) fn restore_session(&mut self, session: SessionView) {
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
        self.find_target(&session.messages);
    }

    /// Finds where the message a search opened starts, once its conversation's MESSAGES are the
    /// transcript. The next frame brings it into view.
    fn find_target(&mut self, messages: &[Message]) {
        let Some(target) = self.target.as_ref().filter(|target| target.session == self.session)
        else {
            return;
        };

        match messages.iter().position(|message| message.id == target.message) {
            Some(index) => {
                let start = render_messages(&messages[..index], &self.name).len();

                self.target_at =
                    Some(Found { start: self.transcript_trimmed + start, shown: None });

                if target.cut {
                    self.missed = "The match is further down this message than the window shows.\n\
                                   Read it all from `krabb session search`."
                        .into();
                }
            }

            // The daemon sends only the end of a very long conversation.
            None => {
                self.target = None;

                self.missed = "That message is older than this window shows.\n\
                               Find it with `krabb session search` in another terminal."
                    .into();
            }
        }
    }

    /// Applies a polled snapshot, and returns whether it was applied rather than deferred.
    pub(super) fn refresh_session(&mut self, session: SessionView) -> bool {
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

        let looking = self.target.as_ref().is_some_and(|target| target.session == session.id);

        if looking
            || self.session != session.id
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

    pub(super) fn observe_context_output(&mut self, value: &str) {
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
            } else if self.context_output.contains(&crate::settings::adopted(&model)) {
                self.chosen_model = Some(model.clone());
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

    pub(super) fn push_output(&mut self, value: String) {
        self.show_shielded(normalize_output(value));
    }

    /// Shows VALUE as body text, which may arrive in pieces that end inside a line.
    pub(super) fn show_shielded(&mut self, value: String) {
        let fresh = match self.reveal_queue.back() {
            Some(last) => last.ends_with('\n'),
            None => self.transcript.is_empty() || self.transcript.ends_with('\n'),
        };

        self.show_output(transcript::shield(&value, &self.name, fresh));
    }

    pub(super) fn show_output(&mut self, value: String) {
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
}
