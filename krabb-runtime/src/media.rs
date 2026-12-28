use std::{
    collections::BTreeSet,
    fs, io,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use krabb_core::types::{Content, Message};
use sha2::{Digest, Sha256};

use crate::state::Store;

const BYTE_LIMIT: u64 = 64 * 1024 * 1024;
const FILE_LIMIT: usize = 1024;

// The caller holds the session store lock through pinning and durable admission.
pub(super) fn admitted(store: &Store, message: &Message, queued: bool) -> bool {
    store.sessions.get(&message.session).is_some_and(|session| {
        session.status != "cancelled"
            && (session.status == "working" || session.inflight.is_none())
            && !session.messages.iter().any(|item| item.id == message.id)
            && (queued || !session.queued.iter().any(|item| item.id == message.id))
            && (session.status != "working"
                || (!queued
                    && session.queued.len() + usize::from(session.inflight.is_some())
                        < crate::state::LIMIT))
    })
}

pub(super) fn pin(content: Vec<Content>, root: &Path) -> Vec<Content> {
    pin_bounded(content, root, BYTE_LIMIT, FILE_LIMIT)
}

fn pin_bounded(
    content: Vec<Content>,
    root: &Path,
    byte_limit: u64,
    file_limit: usize,
) -> Vec<Content> {
    content
        .into_iter()
        .map(|item| {
            let Content::Image { uri, alt } = &item else {
                return item;
            };

            let Some(source) = crate::media_file(uri, root) else {
                return item;
            };

            if directory(root).is_ok_and(|pinned| source.parent() == Some(pinned.as_path())) {
                return item;
            }

            let Some((_, bytes)) = crate::read_image(&source, crate::MEDIA_LIMIT as usize) else {
                return item;
            };

            match retain(root, &bytes, byte_limit, file_limit) {
                Ok(path) => {
                    Content::Image { uri: format!("file://{}", path.display()), alt: alt.clone() }
                }

                Err(error) => {
                    tracing::warn!(kind = ?error.kind(), "Image retention rejected.");
                    Content::Text {
                        text:
                            "[Image omitted because retained media storage is full or unavailable.]"
                                .into(),
                    }
                }
            }
        })
        .collect()
}

fn directory(root: &Path) -> io::Result<PathBuf> {
    let root = fs::canonicalize(root)?;
    let pinned = root.join("pinned");

    match fs::symlink_metadata(&pinned) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(pinned),
        Ok(_) => Err(io::Error::new(io::ErrorKind::PermissionDenied, "Invalid media directory.")),
        Err(error) => Err(error),
    }
}

fn retain(root: &Path, bytes: &[u8], byte_limit: u64, file_limit: usize) -> io::Result<PathBuf> {
    fs::create_dir_all(root.join("pinned"))?;
    let pinned = directory(root)?;
    let destination = pinned.join(format!("{}.bin", crate::hex_digest(Sha256::digest(bytes))));
    let mut total = 0_u64;
    let mut count = 0_usize;
    let mut exists = false;

    // Recount disk state on every admission, including after restart or a failed write.
    for entry in fs::read_dir(&pinned)? {
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;

        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Invalid retained media."));
        }

        total = total.saturating_add(metadata.len());
        count = count.saturating_add(1);
        exists |= entry.path() == destination;

        if total > byte_limit || count > file_limit {
            return Err(full());
        }
    }

    if exists {
        return Ok(destination);
    }

    if bytes.len() as u64 > byte_limit.saturating_sub(total) || count >= file_limit {
        return Err(full());
    }

    krabb_file::save(&destination, bytes)?;
    Ok(destination)
}

fn full() -> io::Error {
    io::Error::new(io::ErrorKind::StorageFull, "Retained media storage limit reached.")
}

/// Removes the retained files under the home's media ROOT, and under the attachments folder of
/// every workspace a conversation uses or HOME's ownership catalog lists, that no session in
/// STORE and no DEFERRED event still names. Returns how many files it removed from conversation
/// folders, which the ownership catalog may still list.
pub(super) fn reclaim<'a>(
    home: Option<&Path>,
    root: &Path,
    store: &Store,
    deferred: impl Iterator<Item = &'a serde_json::Value>,
) -> io::Result<usize> {
    let retained = live(store, deferred);

    sweep(root, &retained)?;

    if !store.admissions.idle() {
        return Ok(0);
    }

    let mut removed = 0;

    for folder in folders(store, home) {
        match sweep(&folder, &retained) {
            Ok(count) => removed += count,

            // Files a failed sweep removed before stopping go uncounted; their entries wait for
            // the next prune, which drops any entry without a file.
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "Conversation attachment cleanup failed.");
            }
        }
    }

    Ok(removed)
}

/// The files that a stored, queued, in-flight, compacted, or original message of any session,
/// or a DEFERRED event, still names.
fn live<'a>(
    store: &Store,
    deferred: impl Iterator<Item = &'a serde_json::Value>,
) -> BTreeSet<PathBuf> {
    let mut retained = BTreeSet::new();

    for session in store.sessions.values() {
        for message in session
            .messages
            .iter()
            .chain(session.queued.iter())
            .chain(session.inflight.iter())
            .chain(session.compacted_context.iter().flatten())
            .chain(session.original.iter())
        {
            for content in &message.content {
                if let Content::Image { uri, .. }
                | Content::File { uri, .. }
                | Content::Audio { uri, .. } = content
                {
                    reference(uri, &mut retained);
                }
            }
        }
    }

    for event in deferred {
        references(event, &mut retained);
    }

    retained
}

/// Removes Krabb's own `<sha256>.bin` files in ROOT's `pinned` folder that RETAINED lacks.
/// Links are never followed: a linked `pinned` folder is refused, and only regular files go.
fn sweep(root: &Path, retained: &BTreeSet<PathBuf>) -> io::Result<usize> {
    let pinned = match directory(root) {
        Ok(pinned) => pinned,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };

    let mut removed = 0;

    for entry in fs::read_dir(&pinned)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let managed = name.strip_suffix(".bin").is_some_and(|hash| {
            hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        });

        if managed && entry.file_type()?.is_file() && !retained.contains(&entry.path()) {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }

    Ok(removed)
}

/// The attachments folders of the workspaces STORE's conversations keep their files in: a
/// worktree's own, or one per channel or client in a shared workspace. Linked folders are left
/// out, so a sweep never reaches through one.
fn folders(store: &Store, home: Option<&Path>) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();

    let real = |path: &Path| {
        fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
    };

    let mut workspaces = store
        .sessions
        .values()
        .filter_map(|session| session.directory.clone())
        .collect::<BTreeSet<_>>();

    // A workspace whose last conversation was removed is known only to the catalog.
    workspaces.extend(home.map(catalogued).unwrap_or_default());

    for workspace in &workspaces {
        let attachments = workspace.join("attachments");

        if !real(&attachments) {
            continue;
        }

        if crate::worktree::isolated(workspace) {
            found.insert(attachments);
            continue;
        }

        for entry in fs::read_dir(&attachments).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                found.insert(entry.path());
            }
        }
    }

    found
}

/// The workspaces HOME's ownership catalog lists. Sweeping is housekeeping, so an unreadable
/// catalog skips them until the next save.
fn catalogued(home: &Path) -> BTreeSet<PathBuf> {
    let roots = match krabb_file::Ownership::roots(home) {
        Ok(roots) => roots,

        Err(error) => {
            tracing::debug!(kind = ?error.kind(), "Catalogued attachment folders skipped.");
            return BTreeSet::new();
        }
    };

    // Roots are stored canonical, so one that now resolves elsewhere was replaced by a link.
    let unmoved = |root: &PathBuf| fs::canonicalize(root).is_ok_and(|real| real == *root);

    roots.into_iter().filter(unmoved).collect()
}

/// Channel attachments copied into their conversation's folder before the message that names
/// them is saved. While one is on its way, those folders are not reclaimed, since no stored
/// message points to its file yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Admissions(Arc<AtomicUsize>);

impl Admissions {
    /// Counts one admission until the returned guard drops. The caller holds the session store
    /// lock, so no save can reclaim between the count and the copy.
    pub(crate) fn begin(&self) -> Admission {
        self.0.fetch_add(1, Ordering::AcqRel);

        Admission(Arc::clone(&self.0))
    }

    fn idle(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }
}

pub(crate) struct Admission(Arc<AtomicUsize>);

impl Drop for Admission {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn reference(uri: &str, retained: &mut BTreeSet<PathBuf>) {
    if let Some(path) = uri.strip_prefix("file://")
        && let Ok(path) = fs::canonicalize(path)
    {
        retained.insert(path);
    }
}

fn references(value: &serde_json::Value, retained: &mut BTreeSet<PathBuf>) {
    match value {
        serde_json::Value::String(uri) => reference(uri, retained),

        serde_json::Value::Array(items) => {
            for item in items {
                references(item, retained);
            }
        }

        serde_json::Value::Object(items) => {
            for item in items.values() {
                references(item, retained);
            }
        }

        _ => {}
    }
}

#[cfg(test)]
mod tests;

/// Retain conversation attachments in their selected storage before durable admission.
pub(super) fn archive(
    content: Vec<Content>,
    source: &Path,
    destination: &Path,
) -> io::Result<Vec<Content>> {
    archive_as(content, source, destination, false)
}

/// Archives a message being admitted, leaving out an attachment that cannot be kept: failing
/// the message would make the channel read it again, and stall on it for good. Moving stored
/// media stays strict, since leaving a file out there would lose it.
pub(super) fn admit(
    content: Vec<Content>,
    source: &Path,
    destination: &Path,
) -> io::Result<Vec<Content>> {
    archive_as(content, source, destination, true)
}

fn archive_as(
    content: Vec<Content>,
    source: &Path,
    destination: &Path,
    lenient: bool,
) -> io::Result<Vec<Content>> {
    if source == destination {
        return Ok(content);
    }

    let mut output = Vec::with_capacity(content.len());

    for mut item in content {
        let uri = match &mut item {
            Content::Image { uri, .. } | Content::File { uri, .. } | Content::Audio { uri, .. } => {
                uri
            }

            _ => {
                output.push(item);
                continue;
            }
        };

        if crate::media_file(uri, destination).is_none() {
            if let Some(path) = crate::media_file(uri, source) {
                match copied(&path, destination) {
                    Ok(path) => *uri = format!("file://{}", path.display()),

                    Err(error)
                        if lenient
                            && matches!(
                                error.kind(),
                                io::ErrorKind::StorageFull | io::ErrorKind::FileTooLarge
                            ) =>
                    {
                        item = Content::Text {
                            text: "[Attachment omitted because retained media storage is full or \
                                   the file is too large.]"
                                .into(),
                        };
                    }

                    Err(error) => return Err(error),
                }
            } else if uri.starts_with("file://") {
                item =
                    Content::Text { text: "[Attachment unavailable in this conversation.]".into() };
            }
        }

        output.push(item);
    }

    Ok(output)
}

/// Copies the attachment at PATH into DESTINATION's retained files, within their limits.
fn copied(path: &Path, destination: &Path) -> io::Result<PathBuf> {
    let mut bytes = Vec::new();

    fs::File::open(path)?.take(crate::MEDIA_LIMIT + 1).read_to_end(&mut bytes)?;

    if bytes.len() as u64 > crate::MEDIA_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Attachment exceeds the media limit.",
        ));
    }

    retain(destination, &bytes, BYTE_LIMIT, FILE_LIMIT)
}

pub(super) fn release(content: &[Content], source: &Path, destination: &Path) {
    if source == destination {
        return;
    }

    for item in content {
        let uri = match item {
            Content::Image { uri, .. } | Content::File { uri, .. } | Content::Audio { uri, .. } => {
                uri
            }

            _ => continue,
        };

        if let Some(path) = crate::media_file(uri, source)
            && path.parent() != Some(source.join("pinned").as_path())
        {
            let _ = fs::remove_file(path);
        }
    }
}
