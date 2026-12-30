//! Appends to session history and saves its compaction.

use super::*;

impl Store {
    #[cfg(test)]
    pub fn push(&mut self, id: &str, message: Message) -> std::io::Result<()> {
        self.push_with_status(id, message, false, false, None)
    }

    pub fn append(&mut self, id: &str, message: Message) -> std::io::Result<()> {
        self.push_with_status(id, message, true, false, None)
    }

    pub fn append_notice(&mut self, id: &str, message: Message) -> std::io::Result<()> {
        if !self.sessions.contains_key(id) || message.session != id {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Originating session was not found.",
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.messages.push(message);
                compact_messages(&mut session.messages, store.limits.messages);
                session.updated = now();
            }
        })
    }

    /// Saves a turn's progress message in its conversation, ahead of the final reply.
    pub fn append_progress(&mut self, id: &str, text: &str) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Originating session was not found.",
            ));
        };

        if session.kind != SessionKind::Conversation
            || (session.inflight.is_none() && session.status != "working")
        {
            return Ok(());
        }

        let stamp =
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |value| value.as_nanos());

        let message = Message {
            id: format!("progress-at-{stamp}"),
            session: id.into(),
            role: Role::Assistant,
            sender: None,
            content: vec![Content::Text { text: text.into() }],
        };

        self.append_notice(id, message)
    }

    /// Posts a host message in conversation SESSION, and sends it too when the conversation is
    /// in a channel. ID names it, so the same notice is sent once.
    pub fn host_notice(&mut self, session: &str, id: &str, text: &str) -> std::io::Result<()> {
        let conversation = self.sessions.get(session).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "The conversation was not found.")
        })?;

        let target = conversation.channel.clone().zip(conversation.chat.clone());
        let (private, thread) = (conversation.private, conversation.thread.clone());

        let message = Message {
            id: format!("{id}-at-{}", now()),
            session: session.into(),
            role: Role::Assistant,
            sender: Some(krabb_core::types::SYSTEM.into()),
            content: vec![Content::Text { text: text.into() }],
        };

        self.append_notice(session, message)?;

        match target {
            Some((channel, chat)) => self.queue_delivery(id, channel, chat, private, thread, text),
            None => Ok(()),
        }
    }

    pub fn queue_delivery(
        &mut self,
        id: impl Into<String>,
        channel: impl Into<String>,
        chat: impl Into<String>,
        private: bool,
        thread: Option<String>,
        text: impl Into<String>,
    ) -> std::io::Result<()> {
        let id = id.into();

        let exists = self.outbox.iter().any(|delivery| delivery.id == id);

        if !exists {
            self.make_room(1)?;
        }

        if !exists && self.outbox.len() >= LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Delivery outbox is full, and no message was discarded.",
            ));
        }

        let channel = channel.into();
        let chat = chat.into();
        let text = text.into();

        self.change(|store| {
            if !store.outbox.iter().any(|delivery| delivery.id == id) {
                store.outbox.push(Delivery {
                    id,
                    channel,
                    chat,
                    private,
                    thread,
                    text,
                    attempts: 0,
                    created: now(),
                    status: DeliveryStatus::Pending,
                    last_error: None,
                    message_id: None,
                    updated: now(),
                });
            }
        })
    }

    pub fn append_reserved(
        &mut self,
        id: &str,
        owner: &str,
        message: Message,
    ) -> std::io::Result<()> {
        let session = self.sessions.get(id).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Session was not found.")
        })?;

        if session.inflight.is_some()
            || session.status != "working"
            || session.reservation_owner.as_deref() != Some(owner)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Session reservation is unavailable.",
            ));
        }

        if let Some(existing) = session.messages.iter().find(|saved| saved.id == message.id) {
            return if existing == &message {
                self.check_input(id, &message)?;
                Ok(())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "This message identity is already saved with different content.",
                ))
            };
        }

        self.push_with_status(id, message, true, true, None)
    }

    pub fn set_compacted_context_reserved(
        &mut self,
        id: &str,
        owner: &str,
        context: Vec<Message>,
    ) -> std::io::Result<()> {
        let session = self.sessions.get(id).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Session was not found.")
        })?;

        if session.inflight.is_some()
            || session.status != "working"
            || session.reservation_owner.as_deref() != Some(owner)
            || context.iter().any(|message| message.session != id)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Session reservation is unavailable.",
            ));
        }

        let through = session.messages.last().map(|message| message.id.clone());

        self.commit_compaction(id, through, context)
    }

    /// Saves an idle session's compacted context unless messages arrived after `through`.
    pub fn set_compacted_context(
        &mut self,
        id: &str,
        through: &str,
        context: Vec<Message>,
    ) -> std::io::Result<bool> {
        let Some(session) = self.sessions.get(id) else {
            return Ok(false);
        };

        if session.replying()
            || session.messages.last().map(|message| message.id.as_str()) != Some(through)
            || context.iter().any(|message| message.session != id)
        {
            return Ok(false);
        }

        self.commit_compaction(id, Some(through.to_owned()), context)?;

        Ok(true)
    }

    fn commit_compaction(
        &mut self,
        id: &str,
        through: Option<String>,
        context: Vec<Message>,
    ) -> std::io::Result<()> {
        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.compacted_through = through;
                session.compacted_context = Some(context);
                session.context_usage = None;
                session.updated = now();
            }
        })
    }

    pub(crate) fn compact(
        &mut self,
        id: &str,
        record: &crate::compaction::Record,
    ) -> std::io::Result<bool> {
        let Some(session) = self.sessions.get(id) else {
            return Ok(false);
        };

        if session.status != "working" || record.summary.session != id {
            return Ok(false);
        }

        let mut context = self.resolved_context(id)?;

        if !record.apply(&mut context).map_err(std::io::Error::other)? {
            return Ok(false);
        }

        self.change(|store| {
            let session = store.sessions.get_mut(id).unwrap();
            session.compacted_through = session.messages.last().map(|message| message.id.clone());
            session.compacted_context = Some(context);
            session.updated = now();
        })?;

        Ok(true)
    }

    pub(super) fn push_with_status(
        &mut self,
        id: &str,
        message: Message,
        resume_cancelled: bool,
        preserve_working: bool,
        task: Option<&str>,
    ) -> std::io::Result<()> {
        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        if self.check_input(id, &message)? {
            return Ok(());
        }

        self.change(|store| {
            if let Some(task) = task.filter(|task| *task != id)
                && let Some(journal) = store.sessions.get_mut(task)
            {
                let mut entry = message.clone();
                entry.session = task.into();
                journal.messages.push(entry);
                compact_messages(&mut journal.messages, store.limits.messages);
            }

            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            session.messages.push(message);

            compact_messages(&mut session.messages, store.limits.messages);

            session.updated = now();

            if preserve_working {
                session.status = "working".into();

                if session.reservation_until.is_some() {
                    session.reservation_until = Some(now().saturating_add(TUI_RESERVATION_TTL));
                }
            } else if session.status != "cancelled" || resume_cancelled {
                session.status = "idle".into();
                session.reservation_until = None;
                session.reservation_owner = None;
            }
        })
    }

    pub fn clear_history(&mut self, id: &str) -> std::io::Result<()> {
        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.messages.clear();
                session.commands.clear();
                session.references.clear();
                session.compacted_through = None;
                session.compacted_context = None;
                session.context_usage = None;
                session.updated = now();
            }
        })
    }
}
