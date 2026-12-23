//! Searches workspace files within node, byte, depth, and time budgets.

use super::*;

#[cfg(test)]
pub(super) fn search(
    path: &Path,
    policy: &Policy,
    needle: &str,
    hits: &mut Vec<String>,
) -> krabb_core::Result<()> {
    let mut budget = Search::new();

    search_at(path, policy, needle, hits, None, &mut budget, 0)
}

pub(super) fn searches() -> Arc<Semaphore> {
    Arc::clone(SEARCHES.get_or_init(|| Arc::new(Semaphore::new(1))))
}

pub(super) struct Search {
    pub(super) nodes: usize,
    pub(super) directories: usize,
    pub(super) files: usize,
    pub(super) bytes: u64,
    started: Instant,
    cancel: Arc<AtomicBool>,
}

impl Search {
    #[cfg(test)]
    pub(super) fn new() -> Self {
        Self::with_cancel(Arc::new(AtomicBool::new(false)))
    }

    pub(super) fn with_cancel(cancel: Arc<AtomicBool>) -> Self {
        Self { nodes: 0, directories: 0, files: 0, bytes: 0, started: Instant::now(), cancel }
    }

    fn check(&self) -> krabb_core::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(denied("Search was cancelled"))
        } else {
            Ok(())
        }
    }

    pub(super) fn visit(&mut self, depth: usize, directory: bool) -> krabb_core::Result<()> {
        self.check()?;

        if depth > SEARCH_DEPTH {
            return Err(denied("Search exceeds the directory depth limit"));
        }

        if self.started.elapsed() > SEARCH_TIME {
            return Err(denied("Search exceeds the time limit"));
        }

        self.nodes = self.nodes.saturating_add(1);

        if self.nodes > SEARCH_NODES {
            return Err(denied("Search exceeds the entry limit"));
        }

        let count = if directory { &mut self.directories } else { &mut self.files };

        *count = count.saturating_add(1);

        let limit = if directory { SEARCH_DIRECTORIES } else { SEARCH_FILES };

        if *count > limit {
            return Err(denied(if directory {
                "Search exceeds the directory limit"
            } else {
                "Search exceeds the file limit"
            }));
        }

        Ok(())
    }

    pub(super) fn read(&mut self, size: u64) -> krabb_core::Result<()> {
        self.check()?;
        self.bytes = self.bytes.saturating_add(size);

        if self.bytes > SEARCH_BYTES {
            return Err(denied("Search exceeds the byte limit"));
        }

        Ok(())
    }
}

pub(super) fn search_at(
    path: &Path,
    policy: &Policy,
    needle: &str,
    hits: &mut Vec<String>,
    workspace: Option<&Path>,
    budget: &mut Search,
    depth: usize,
) -> krabb_core::Result<()> {
    let display = file_at(policy, path.to_string_lossy().as_ref(), workspace)?;

    if !display.exists() {
        return Ok(());
    }

    let path = confined(policy, display.to_string_lossy().as_ref(), workspace, false)?;

    search_confined(&path, needle, hits, budget, depth)
}

/// Whether an entry that failed to open with ERROR is left out of a search without ending it.
#[cfg(unix)]
fn skippable(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound)
}

pub(super) fn search_confined(
    path: &Confined,
    needle: &str,
    hits: &mut Vec<String>,
    budget: &mut Search,
    depth: usize,
) -> krabb_core::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let fd = match path.open(OFlags::RDONLY | OFlags::NONBLOCK) {
            Ok(fd) => fd,

            // One entry that is closed to this user, or gone since it was listed, must not end
            // the search of everything else. The folder that was asked for still has to open.
            Err(error) if depth > 0 && skippable(&error) => return Ok(()),

            Err(error) => return Err(denied(format!("Search failed: {error}"))),
        };

        let metadata = std::fs::File::from(
            fd.try_clone().map_err(|error| denied(format!("Search failed: {error}")))?,
        )
        .metadata()
        .map_err(|error| denied(format!("Search failed: {error}")))?;

        budget.visit(depth, metadata.is_dir())?;

        if metadata.is_dir() {
            let mut directory =
                Dir::new(fd).map_err(|error| denied(format!("Search failed: {error}")))?;

            for entry in &mut directory {
                let entry = entry.map_err(|error| denied(format!("Search failed: {error}")))?;
                let entry_name = entry.file_name().to_string_lossy();

                if matches!(entry_name.as_ref(), "." | "..") || reserved(&entry_name) {
                    continue;
                }

                if entry.file_type().is_symlink() {
                    continue;
                }

                // The name as stored, since a lossy copy of other bytes would no longer open.
                let name = std::ffi::OsStr::from_bytes(entry.file_name().to_bytes()).to_owned();

                if state_homes().contains(&path.display.join(&name)) {
                    continue;
                }

                let child =
                    path.child(name).map_err(|error| denied(format!("Search failed: {error}")))?;

                search_confined(&child, needle, hits, budget, depth + 1)?;
            }
        } else if metadata.is_file() {
            budget.read(metadata.len())?;

            if let Ok(text) = read_text(std::fs::File::from(fd)) {
                for (line, value) in text.lines().enumerate() {
                    budget.check()?;

                    if value.contains(needle) {
                        if hits.len() >= HIT_LIMIT {
                            return Err(denied("Search exceeds the result limit"));
                        }

                        hits.push(format!("{}:{}", path.display.display(), line + 1));
                    }
                }
            }
        }

        Ok(())
    }

    #[cfg(not(unix))]
    {
        let metadata = std::fs::metadata(&path.path)
            .map_err(|error| denied(format!("Search failed: {error}")))?;

        budget.visit(depth, metadata.is_dir())?;

        if metadata.is_dir() {
            #[cfg(windows)]
            let _guards = lock_parents(&path.path.join(".krabb-directory-lock"), false)
                .map_err(|error| denied(format!("Search failed: {error}")))?;

            for entry in std::fs::read_dir(&path.path)
                .map_err(|error| denied(format!("Search failed: {error}")))?
            {
                let entry = entry.map_err(|error| denied(format!("Search failed: {error}")))?;

                if entry
                    .file_type()
                    .map_err(|error| denied(format!("Search failed: {error}")))?
                    .is_symlink()
                {
                    continue;
                }

                if reserved(&entry.file_name().to_string_lossy())
                    || state_homes().contains(&path.display.join(entry.file_name()))
                {
                    continue;
                }

                let child = path
                    .child(entry.file_name())
                    .map_err(|error| denied(format!("Search failed: {error}")))?;

                search_confined(&child, needle, hits, budget, depth + 1)?;
            }
        } else if metadata.is_file() {
            budget.read(metadata.len())?;

            if let Ok(text) = read_text(
                open_confined(&path.path, false)
                    .map_err(|error| denied(format!("Search failed: {error}")))?,
            ) {
                for (line, value) in text.lines().enumerate() {
                    budget.check()?;

                    if value.contains(needle) {
                        if hits.len() >= HIT_LIMIT {
                            return Err(denied("Search exceeds the result limit"));
                        }

                        hits.push(format!("{}:{}", path.display.display(), line + 1));
                    }
                }
            }
        }

        Ok(())
    }
}

pub(super) fn search_request(
    policy: &Policy,
    path: &str,
    needle: &str,
    workspace_path: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> krabb_core::Result<Vec<String>> {
    let workspace = workspace(workspace_path)?;

    let path = file_at(policy, path, workspace.as_deref())?;
    let mut hits = Vec::new();
    let mut budget = Search::with_cancel(cancel);

    search_at(&path, policy, needle, &mut hits, workspace.as_deref(), &mut budget, 0)?;
    Ok(hits)
}

pub(super) fn read_text(file: std::fs::File) -> std::io::Result<String> {
    let mut bytes = Vec::new();

    file.take((FILE_LIMIT as u64).saturating_add(1)).read_to_end(&mut bytes)?;

    if bytes.len() > FILE_LIMIT {
        return Err(std::io::Error::new(ErrorKind::FileTooLarge, "file exceeds the size limit"));
    }

    String::from_utf8(bytes).map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))
}
