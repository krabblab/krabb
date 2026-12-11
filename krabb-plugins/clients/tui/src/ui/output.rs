//! How replies, notices, and status lines enter the transcript, typed out or at once.

use super::*;

impl App {
    pub(super) fn reveal_next(&mut self) {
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
    pub(super) fn revealing(&self) -> bool {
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

    pub(super) fn reveal_all(&mut self) {
        if self.reveal_queue.is_empty() {
            return;
        }

        let visible = self.reveal_queue.drain(..).collect::<String>();
        self.reveal_bytes = 0;
        self.append_visible(&visible);
    }

    pub(super) fn append_visible(&mut self, value: &str) {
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
    pub(super) fn refresh_transcript_layout(&mut self, width: u16) {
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

    pub(super) fn invalidate_transcript_layout(&mut self) {
        self.transcript_generation = self.transcript_generation.wrapping_add(1);

        if let Some(layout) = self.transcript_layout.take() {
            self.reusable_layout = Some(layout);
        }
    }

    pub(super) fn push_bot(&mut self, value: String) {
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

    pub(super) fn push_assistant_output(&mut self, value: String) -> Vec<SavedInteraction> {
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

    pub(super) fn push_assistant_text(&mut self, value: String) -> Vec<SavedInteraction> {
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

    pub(super) fn discard_draft(&mut self) {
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
    pub(super) fn replace_draft(&mut self, value: String) -> Vec<SavedInteraction> {
        self.discard_draft();
        self.reveal_all();

        let typewriter = std::mem::replace(&mut self.typewriter, false);
        let interactions = self.push_assistant_output(value);

        self.typewriter = typewriter;
        interactions
    }

    pub(super) fn push_user(&mut self, value: &str) {
        let label = format_role_label("You", Some(&current_timestamp()));
        self.push_label(&label);
        let text = normalize_output(format!("{value}\n"));

        self.append_visible(&transcript::shield(&text, &self.name, true));
    }

    pub(super) fn push_system(&mut self, value: &str) {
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
    pub(super) fn start_queued(&mut self, id: &str, text: &str) {
        self.queue.retain(|item| item.id != id);

        self.transcript_scroll.follow_latest();

        if !self.drawn.contains(id) {
            self.push_user(text);
        }

        self.reply_pending = true;
        self.reply_system = false;
        self.begin_interaction(text);
    }

    pub(super) fn queued_input(&mut self, input: &str, receipt: &str, rejected: bool) {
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

    pub(super) fn push_progress(&mut self, value: &str) {
        let label = format_role_label(&self.name, Some(&current_timestamp()));

        self.push_notice(&label, value);
    }

    pub(super) fn push_control_notice(&mut self, value: &str) {
        let label = format_role_label("System", Some(&current_timestamp()));

        self.push_notice(&label, value);
    }

    /// Shows the host's line about work still running in place of the one before it.
    pub(super) fn push_status(&mut self, value: &str) {
        self.clear_status();

        let label = format_role_label("System", Some(&current_timestamp()));
        let range = self.push_notice(&label, value);
        let block = self.visible(&range).unwrap_or_default().to_owned();

        self.host_line = Some(HostLine { range, block });
    }

    /// Lets go of what belongs to the turn alone. A later turn's lines never land beside this
    /// one's draft, and the saved session never holds the status line.
    pub(super) fn settle(&mut self) {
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
    pub(super) fn visible(&self, range: &std::ops::Range<usize>) -> Option<&str> {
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
        let text = &transcript::shield(text, &self.name, true);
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

    pub(super) fn push_system_output(&mut self, value: &str) {
        if self.reply_pending {
            self.push_system_label();
            self.reply_pending = false;
        }

        let value = normalize_output(value.to_owned());
        let _ = self.capture_interaction_output(&value);
        self.observe_context_output(&value);
        self.show_shielded(value);
    }

    pub(super) fn push_request_failure(&mut self, value: &str) {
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
}
