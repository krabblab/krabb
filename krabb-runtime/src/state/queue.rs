use super::*;

impl Store {
    /// Marks the turn reserved for session ID as begun, in a saved change, so a crash after it
    /// never puts its message back in the queue.
    pub fn begin_turn(&mut self, id: &str) -> std::io::Result<()> {
        if self.sessions.get(id).is_none_or(|session| session.starting.is_none()) {
            return Ok(());
        }

        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.starting = None;
            }
        })
    }

    /// Removes the queued message REQUEST of session ID, whose sender may no longer write there.
    pub fn refuse(&mut self, id: &str, request: &str) -> std::io::Result<()> {
        self.change(|store| {
            if let Some(session) = store.sessions.get_mut(id) {
                session.queued.retain(|message| message.id != request);
                session.queue_roles.remove(request);
                session.updated = now();
            }
        })
    }

    /// Removes SENDER's queued message before its turn starts, and returns whether it was waiting.
    pub fn unqueue(&mut self, id: &str, request: &str, sender: &str) -> std::io::Result<bool> {
        let Some(session) = self.sessions.get(id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Session was not found.",
            ));
        };

        let own =
            |message: &Message| message.id == request && message.sender.as_deref() == Some(sender);

        if !session.queued.iter().any(own) {
            return Ok(false);
        }

        self.change(|store| {
            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            session.queued.retain(|message| message.id != request);
            session.queue_roles.remove(request);
            session.updated = now();
        })?;

        Ok(true)
    }

    /// Reserves an idle session for OWNER and moves the queue's first message from SENDER into
    /// the conversation in one saved change. If the reservation ends before its turn begins, the
    /// message goes back to the head of the queue.
    pub fn reserve_next(
        &mut self,
        id: &str,
        owner: String,
        sender: &str,
    ) -> std::io::Result<Option<Message>> {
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

        let idle = !session.reservation_active
            && session.inflight.is_none()
            && session.status != "working";

        let Some(next) = session.queued.first().filter(|message| {
            idle && message.role == Role::User && message.sender.as_deref() == Some(sender)
        }) else {
            return Ok(None);
        };

        let message = next.clone();

        self.change(|store| {
            let Some(session) = store.sessions.get_mut(id) else {
                return;
            };

            session.queued.remove(0);
            session.queue_roles.remove(&message.id);

            if !session.messages.iter().any(|item| item.id == message.id) {
                session.messages.push(message.clone());

                compact_messages(&mut session.messages, store.limits.messages);
            }

            session.status = "working".into();
            session.reservation_until = Some(now().saturating_add(TUI_RESERVATION_TTL));
            session.reservation_owner = Some(owner);
            session.starting = Some(message.id.clone());
            session.updated = now();
        })?;

        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> (PathBuf, Store) {
        let root = std::env::temp_dir().join(format!(
            "krabb-state-queue-{name}-{}-{}",
            std::process::id(),
            now()
        ));

        let _ = std::fs::remove_dir_all(&root);
        let mut store = Store::load(root.join("sessions.json")).unwrap();

        store.create("main", "fixture").unwrap();
        (root, store)
    }

    fn typed(id: &str, sender: &str) -> Message {
        Message {
            id: id.into(),
            session: "main".into(),
            role: Role::User,
            sender: Some(sender.into()),
            content: vec![Content::Text { text: format!("text {id}") }],
        }
    }

    #[test]
    fn a_message_whose_turn_never_began_goes_back_to_the_head_of_the_queue() {
        let (root, mut store) = store("requeue");

        store.queue_with_roles("main", typed("1", "tui"), Vec::new()).unwrap();
        store.queue_with_roles("main", typed("2", "tui"), Vec::new()).unwrap();

        assert_eq!(store.reserve_next("main", "owner".into(), "tui").unwrap().unwrap().id, "1");

        store.set_status("main", "idle").unwrap();

        let session = &store.sessions["main"];
        let queued = session.queued.iter().map(|message| message.id.as_str()).collect::<Vec<_>>();

        assert_eq!(queued, ["1", "2"]);
        assert!(!session.messages.iter().any(|message| message.id == "1"));
        assert!(!store.unqueue("main", "2", "other").unwrap(), "only its sender may cancel it");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_cancelled_or_begun_turn_never_returns_its_message_to_the_queue() {
        let (root, mut store) = store("settled");

        store.queue_with_roles("main", typed("1", "tui"), Vec::new()).unwrap();
        store.reserve_next("main", "owner".into(), "tui").unwrap();
        store.set_status("main", "cancelled").unwrap();

        assert!(store.sessions["main"].queued.is_empty());
        assert!(store.sessions["main"].starting.is_none());

        store.set_status("main", "idle").unwrap();
        store.queue_with_roles("main", typed("2", "tui"), Vec::new()).unwrap();
        store.reserve_next("main", "owner".into(), "tui").unwrap();
        store.begin_turn("main").unwrap();

        let reloaded = Store::load(root.join("sessions.json")).unwrap();

        assert!(reloaded.sessions["main"].starting.is_none(), "the start must be saved");

        store.set_status("main", "idle").unwrap();

        assert!(store.sessions["main"].queued.is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn starts_queued_messages_in_order_and_only_when_idle() {
        let (root, mut store) = store("order");

        for id in ["1", "2", "3"] {
            store.queue_with_roles("main", typed(id, "tui"), Vec::new()).unwrap();
        }

        let error = store.reserve("main", "typed".into()).unwrap_err();

        assert_eq!(error.to_string(), krabb_core::types::SESSION_BUSY);

        let first = store.reserve_next("main", "a".into(), "tui").unwrap().unwrap();

        assert_eq!(first.id, "1");
        assert!(store.reserve_next("main", "b".into(), "tui").unwrap().is_none());

        store.begin_turn("main").unwrap();
        store.set_status("main", "idle").unwrap();

        let second = store.reserve_next("main", "b".into(), "tui").unwrap().unwrap();
        let recovered = Store::load(root.join("sessions.json")).unwrap();
        let session = &recovered.sessions["main"];

        assert_eq!(second.id, "2");
        assert_eq!(session.queued.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["3"]);

        assert_eq!(
            session.messages.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            ["1", "2"]
        );

        assert_eq!(session.reservation_owner.as_deref(), Some("b"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cancels_only_messages_that_have_not_started() {
        let (root, mut store) = store("cancel");

        store.queue_with_roles("main", typed("1", "tui"), Vec::new()).unwrap();
        store.queue_with_roles("main", typed("2", "tui"), Vec::new()).unwrap();
        store.reserve_next("main", "a".into(), "tui").unwrap();

        assert!(!store.unqueue("main", "1", "tui").unwrap());
        assert!(store.unqueue("main", "2", "tui").unwrap());
        assert!(!store.unqueue("main", "2", "tui").unwrap());
        assert!(store.unqueue("missing", "2", "tui").is_err());

        assert!(
            Store::load(root.join("sessions.json")).unwrap().sessions["main"].queued.is_empty()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn leaves_other_senders_and_full_queues_untouched() {
        let (root, mut store) = store("limit");

        store.queue_with_roles("main", typed("telegram", "7"), Vec::new()).unwrap();

        assert!(store.reserve_next("main", "a".into(), "tui").unwrap().is_none());

        for index in 1..LIMIT {
            store.queue_with_roles("main", typed(&index.to_string(), "tui"), Vec::new()).unwrap();
        }

        let error = store.queue_with_roles("main", typed("over", "tui"), Vec::new()).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(error.to_string(), krabb_core::types::QUEUE_FULL);
        assert_eq!(store.sessions["main"].queued.len(), LIMIT);

        let _ = std::fs::remove_dir_all(root);
    }
}
