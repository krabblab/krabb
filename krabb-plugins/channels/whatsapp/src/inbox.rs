//! Where the WhatsApp event inbox is kept.

use super::*;

pub(super) fn inbox_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/whatsapp/inbox.json",
            "whatsapp-inbox.json",
        )
    })
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn load_inbox() -> krabb_core::Result<Inbox> {
    Inbox::load("WhatsApp", inbox_path())
}
