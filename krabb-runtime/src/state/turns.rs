//! Queues messages and moves turns through begin, reply, reservation, and cancellation.

use super::*;

impl Store {
    #[cfg(test)]
    pub fn queue(&mut self, id: &str, message: Message) -> std::io::Result<()> {
        self.queue_with_roles(id, message, Vec::new())
    }

    pub fn queue_with_roles(
        &mut self,
        id: &str,
        message: Message,
        roles: Vec<String>,
    ) -> std::io::Result<()> {
        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        if self
            .sessions
            .get(id)
            .is_some_and(|session| session.queued.iter().any(|queued| queued.id == message.id))
        {
            return Ok(());
        }

        if self.sessions.get(id).is_some_and(|session| {
            session.queued.len() + usize::from(session.inflight.is_some()) >= LIMIT
        }) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                krabb_core::types::QUEUE_FULL,
            ));
        }

        self.change(|store| {
            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            if roles.is_empty() {
                session.queue_roles.remove(&message.id);
            } else {
                session.queue_roles.insert(message.id.clone(), roles);
            }

            session.queued.push(message);

            if session.status == "cancelled" {
                session.status = "idle".into();
                session.reservation_until = None;
                session.reservation_owner = None;
            }

            session.updated = now();
        })
    }

    #[cfg(test)]
    pub fn take(&mut self, id: &str) -> std::io::Result<Option<Message>> {
        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        let mut message = None;

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id)
                && !session.queued.is_empty()
            {
                message = Some(session.queued.remove(0));

                if let Some(message) = &message {
                    session.queue_roles.remove(&message.id);
                }

                session.updated = now();
            }
        })?;

        Ok(message)
    }

    #[cfg(test)]
    pub fn begin(&mut self, id: &str, message: Message) -> std::io::Result<()> {
        self.begin_with_roles(id, message, Vec::new())
    }

    pub fn begin_with_roles(
        &mut self,
        id: &str,
        message: Message,
        roles: Vec<String>,
    ) -> std::io::Result<()> {
        self.begin_with_roles_clearing_deferred(id, message, roles, None)
    }

    pub fn begin_queued_with_roles(
        &mut self,
        id: &str,
        message: Message,
        roles: Vec<String>,
        channel: &str,
    ) -> std::io::Result<()> {
        self.begin_with_roles_clearing_deferred(id, message, roles, Some(channel))
    }

    fn begin_with_roles_clearing_deferred(
        &mut self,
        id: &str,
        message: Message,
        roles: Vec<String>,
        channel: Option<&str>,
    ) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        };

        if session.has_live_tui_reservation()
            || session.inflight.is_some()
            || (session.status == "working"
                && !session.queued.iter().any(|item| item.id == message.id))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                krabb_core::types::SESSION_BUSY,
            ));
        }

        self.change(|store| {
            if let Some(channel) = channel
                && let Some(events) = store.deferred.get_mut(channel)
            {
                events.retain(|event| {
                    event["id"].as_i64().is_none_or(|value| value.to_string() != message.id)
                        && event["id"].as_str() != Some(&message.id)
                });

                if events.is_empty() {
                    store.deferred.remove(channel);
                }
            }

            if let Some(channel) = channel {
                store.deferred_acknowledged.remove(&seen_key(channel, &message.id));
            }

            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            if let Some(index) = session.queued.iter().position(|item| item.id == message.id) {
                session.queued.remove(index);
            }

            let queued_roles = session.queue_roles.remove(&message.id).unwrap_or_default();

            if !session.messages.iter().any(|item| item.id == message.id) {
                session.messages.push(message.clone());

                compact_messages(&mut session.messages, store.limits.messages);
            }

            session.inflight = Some(message);
            session.inflight_roles = if roles.is_empty() { queued_roles } else { roles };

            session.stream_delivery = None;
            session.phase = safe();
            session.status = "working".into();
            session.reservation_until = None;
            session.reservation_owner = None;
            session.updated = now();
        })
    }

    pub fn clear(&mut self, id: &str, status: &str) -> std::io::Result<()> {
        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        self.change(|store| {
            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            let delivery_id = session.stream_delivery.take();
            session.inflight = None;
            session.inflight_roles.clear();

            if status == "cancelled" {
                session.queued.clear();
                session.queue_roles.clear();
            }

            session.phase = safe();
            session.status = status.into();
            session.reservation_until = None;
            session.reservation_owner = None;
            session.starting = None;
            session.updated = now();

            if let Some(delivery_id) = delivery_id
                && let Some(delivery) =
                    store.outbox.iter_mut().find(|delivery| delivery.id == delivery_id)
                && matches!(delivery.status, DeliveryStatus::Sending | DeliveryStatus::Streaming)
            {
                delivery.status = DeliveryStatus::Uncertain;
                delivery.last_error = Some("The turn ended before streaming completed.".into());
                delivery.updated = now();
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reply(
        &mut self,
        session: &str,
        message: Message,
        id: impl Into<String>,
        channel: impl Into<String>,
        chat: impl Into<String>,
        thread: Option<String>,
        text: impl Into<String>,
    ) -> std::io::Result<()> {
        self.reply_task(None, session, message, id, channel, chat, thread, text)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reply_task(
        &mut self,
        task: Option<&str>,
        session: &str,
        message: Message,
        id: impl Into<String>,
        channel: impl Into<String>,
        chat: impl Into<String>,
        thread: Option<String>,
        text: impl Into<String>,
    ) -> std::io::Result<()> {
        if !self.sessions.contains_key(session) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        let id = id.into();

        let channel = channel.into();
        let chat = chat.into();
        let text = text.into();

        self.check_foreground_reply(task, session, &text)?;

        let private = self.sessions.get(session).is_some_and(|session| session.private);

        let uncertain_delivery = self.outbox.iter().any(|delivery| {
            delivery.id == id
                && matches!(delivery.status, DeliveryStatus::Sending | DeliveryStatus::Uncertain)
        });

        let completing_stream = self
            .sessions
            .get(session)
            .and_then(|session| session.stream_delivery.as_deref())
            .is_some_and(|stream_id| stream_id == id);

        let message_id = completing_stream
            .then(|| self.outbox.iter().find(|delivery| delivery.id == id))
            .flatten()
            .and_then(|delivery| delivery.message_id.clone());

        if !self.outbox.iter().any(|delivery| delivery.id == id) {
            self.make_room(1)?;
        }

        if !self.outbox.iter().any(|delivery| delivery.id == id) && self.outbox.len() >= LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Delivery outbox is full, and no message was discarded.",
            ));
        }

        self.change(|store| {
            if let Some(task) = task {
                store.finish_foreground_reply(task);
            }

            if let Some(session) = store.sessions.get_mut(session) {
                session.messages.push(message);

                compact_messages(&mut session.messages, store.limits.messages);

                session.updated = now();
                session.status = "idle".into();
                session.reservation_until = None;
                session.reservation_owner = None;
                session.inflight = None;
                session.inflight_roles.clear();
                session.stream_delivery = None;
                session.phase = safe();
            }

            if let Some(delivery) = store.outbox.iter_mut().find(|delivery| delivery.id == id) {
                if completing_stream {
                    delivery.channel = channel;
                    delivery.chat = chat;
                    delivery.private = private;
                    delivery.thread = thread;
                    delivery.text = text;
                    delivery.status = if uncertain_delivery {
                        DeliveryStatus::Uncertain
                    } else {
                        DeliveryStatus::Pending
                    };

                    if !uncertain_delivery {
                        delivery.last_error = None;
                    }

                    delivery.message_id = message_id;
                    delivery.updated = now();
                }
            } else {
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

    pub fn set_status(&mut self, id: &str, status: &str) -> std::io::Result<()> {
        if !self.sessions.contains_key(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        }

        self.change(|store| {
            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            if session.status == "cancelled" && session.inflight.is_some() && status != "cancelled"
            {
                return;
            }

            if status == "cancelled" {
                session.queued.clear();
                session.queue_roles.clear();
            }

            session.status = status.into();

            if status == "cancelled" {
                session.starting = None;
            } else if status != "working" {
                session.reservation_until = None;
                session.reservation_owner = None;
                session.requeue_start();
            }

            session.updated = now();
        })
    }

    pub fn reserve(&mut self, id: &str, owner: String) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        };

        if session.is_work() {
            return Err(std::io::Error::other(
                "Internal work sessions cannot reserve interactive turns.",
            ));
        }

        if session.reservation_active
            || session.inflight.is_some()
            || session.status == "working"
            || !session.queued.is_empty()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                krabb_core::types::SESSION_BUSY,
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.status = "working".into();
                session.reservation_until = Some(now().saturating_add(TUI_RESERVATION_TTL));
                session.reservation_owner = Some(owner);
                session.starting = None;
                session.updated = now();
            }
        })
    }

    pub fn recover_reservations(&mut self) -> std::io::Result<()> {
        let current = now();

        let expired = self.sessions.values().any(|session| {
            session.status == "working"
                && session.inflight.is_none()
                && !session.reservation_active
                && reservation_expired(session.reservation_until, session.updated, current)
        });

        if !expired {
            return Ok(());
        }

        self.change(|store| {
            for session in store.sessions.values_mut() {
                if session.status == "working"
                    && session.inflight.is_none()
                    && !session.reservation_active
                    && reservation_expired(session.reservation_until, session.updated, current)
                {
                    session.status = "idle".into();
                    session.reservation_until = None;
                    session.reservation_owner = None;
                    session.requeue_start();
                    session.updated = current;
                }
            }
        })
    }

    pub fn renew_reservation(&mut self, id: &str, owner: &str) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        };

        if session.status != "working"
            || session.inflight.is_some()
            || session.reservation_until.is_none()
            || session.reservation_owner.as_deref() != Some(owner)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Session reservation is unavailable.",
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.reservation_until = Some(now().saturating_add(TUI_RESERVATION_TTL));
            }
        })
    }

    /// Ends the turns that CHANNEL's previous worker left in flight when it failed, so its
    /// sessions take messages again without a daemon restart. Returns how many it ended.
    pub fn release(&mut self, channel: &str) -> std::io::Result<usize> {
        let orphaned = |session: &Session| {
            session.channel.as_deref() == Some(channel)
                && (session.status == "working" || session.inflight.is_some())
        };

        if !self.sessions.values().any(orphaned) {
            return Ok(0);
        }

        let mut released = 0;

        self.change(|store| {
            for session in store.sessions.values_mut().filter(|session| orphaned(session)) {
                if interrupt(session) {
                    session.updated = now();
                    released += 1;
                }
            }
        })?;

        Ok(released)
    }

    /// Whether a message for session ID is dropped with a cancelled reply, and otherwise ends
    /// the cancel by setting the session idle. A message is dropped while the cancelled turn
    /// is still in flight or within `CANCEL_WINDOW` of the session's last change, which a cancel
    /// or the end of the cancelled turn makes, since such a message was likely sent before it.
    pub fn cancelling(&mut self, id: &str) -> std::io::Result<bool> {
        let Some(session) = self.sessions.get(id) else { return Ok(false) };

        if session.status != "cancelled" {
            return Ok(false);
        }

        let recent = now().saturating_sub(session.updated) < CANCEL_WINDOW;

        if session.inflight.is_some() || recent {
            return Ok(true);
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.status = "idle".into();
                session.updated = now();
            }
        })?;

        Ok(false)
    }

    pub fn cancel(&mut self, id: &str) -> std::io::Result<()> {
        let active = self.sessions.get(id).is_some_and(|session| session.inflight.is_some());

        if active {
            self.set_status(id, "cancelled")?;
        } else {
            self.clear(id, "cancelled")?;
        }

        self.cancel_tasks(id)?;
        Ok(())
    }

    #[cfg(test)]
    pub fn phase(&mut self, id: &str, phase: &str) -> std::io::Result<()> {
        self.phase_with_task(id, phase, None)
    }

    pub(super) fn phase_with_task(
        &mut self,
        id: &str,
        phase: &str,
        task_id: Option<&str>,
    ) -> std::io::Result<()> {
        if !matches!(phase, "safe" | "unsafe") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Lease phase is invalid.",
            ));
        }

        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        };

        if phase == "unsafe"
            && self
                .tasks
                .get(task_id.unwrap_or(id))
                .is_some_and(|task| task.status != TaskStatus::Running)
        {
            return Err(std::io::Error::other("The task is stopping or no longer active."));
        }

        if session.inflight.is_none() && !session.has_live_tui_reservation() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Session has no active turn lease.",
            ));
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.phase = phase.into();
                session.updated = now();
            }

            if phase == "unsafe"
                && let Some(task) = store.tasks.get_mut(task_id.unwrap_or(id))
            {
                task.unsafe_step = true;
            }
        })
    }
}
