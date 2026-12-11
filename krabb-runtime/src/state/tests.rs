use super::{
    DeliveryStatus, HISTORY_BYTES, LIMIT, Session, Store, WORK_SESSION_LIMIT, compact_messages,
    message_bytes, save_file, valid,
};

use krabb_core::types::{Content, ContextUsage, Message, Role};

use std::collections::BTreeMap;

mod catalog;
mod deliveries;
mod events;
mod history;
mod sessions;
mod turns;

fn message(id: usize, session: &str) -> Message {
    Message {
        id: id.to_string(),
        session: session.into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Text { text: "hello".into() }],
    }
}
