//! Checks that every path a patch touches stays inside the workspace.

use super::*;

/// The old and new line counts of a hunk header such as `@@ -3,2 +3 @@`, where a missing count
/// is one line.
pub(super) fn hunk(line: &str) -> Option<(usize, usize)> {
    let mut ranges = line.strip_prefix("@@ -")?.split(' ');

    let count = |range: &str| match range.split_once(',') {
        Some((_, count)) => count.parse().ok(),
        None => range.parse::<usize>().ok().map(|_| 1),
    };

    let old = count(ranges.next()?)?;
    let new = count(ranges.next()?.strip_prefix('+')?)?;

    Some((old, new))
}

/// What a hunk's body still holds after LINE, or none when its counts do not allow LINE, which
/// is then read as a header again.
pub(super) fn rest(line: &str, (old, new): (usize, usize)) -> Option<(usize, usize)> {
    match line.as_bytes().first() {
        Some(b'-') if old > 0 => Some((old - 1, new)),
        Some(b'+') if new > 0 => Some((old, new - 1)),
        Some(b' ') | None if old > 0 && new > 0 => Some((old - 1, new - 1)),
        Some(b'\\') => Some((old, new)),
        _ => None,
    }
}

/// The patch header lines that name a path as Git will use it, without a leading folder.
pub(super) const PATCH_MOVES: [&str; 6] =
    ["rename from ", "rename to ", "rename old ", "rename new ", "copy from ", "copy to "];

/// The patch header lines that carry a file's mode.
pub(super) const PATCH_MODES: [&str; 4] =
    ["new file mode ", "deleted file mode ", "new mode ", "old mode "];

#[cfg(test)]
pub(super) fn patch_paths(policy: &Policy, text: &str) -> krabb_core::Result<()> {
    patch_paths_at(policy, text, None)
}

pub(super) fn patch_paths_at(
    policy: &Policy,
    text: &str,
    workspace: Option<&Path>,
) -> krabb_core::Result<()> {
    let mut paths = Vec::new();

    // Git reads mode lines only between a `diff --git` line and the first hunk.
    let mut header = false;

    // The old and new lines the current hunk still holds. Its body is content, so a removed
    // `-- comment` there is never read as a `--- ` path.
    let mut body = (0, 0);

    for line in text.lines() {
        if body != (0, 0) {
            if let Some(rest) = rest(line, body) {
                body = rest;
                continue;
            }

            body = (0, 0);
        }

        // A link or submodule entry would point outside the workspace under a name inside it,
        // which later commands would follow unasked. Git keeps only a mode's type bits, so any
        // other spelling could still name a link.
        let mode = PATCH_MODES.iter().find_map(|prefix| line.strip_prefix(prefix));

        if header && mode.is_some_and(|mode| !matches!(mode.trim_end(), "100644" | "100755")) {
            return Err(denied("Patches may only create or change regular files"));
        }

        if line.starts_with("@@") {
            header = false;
            body = hunk(line).unwrap_or_default();
        }

        if let Some(value) = line.strip_prefix("diff --git ") {
            header = true;

            let mut parts = value.split_whitespace();

            if let (Some(from), Some(to)) = (parts.next(), parts.next()) {
                paths.extend([(from, true), (to, true)]);
            }
        } else if let Some(value) = line.strip_prefix("--- ").or_else(|| line.strip_prefix("+++ "))
            && let Some(path) = value.split_whitespace().next()
        {
            paths.push((path, true));
        } else if let Some(value) = PATCH_MOVES.iter().find_map(|prefix| line.strip_prefix(prefix))
            && let Some(path) = value.split_whitespace().next()
        {
            paths.push((path, false));
        }
    }

    if paths.is_empty() {
        return Err(denied("Patch does not declare any file paths"));
    }

    for (path, prefixed) in paths {
        if path == "/dev/null" {
            continue;
        }

        if path.starts_with('"') {
            return Err(denied("Patch file names must be plain, unquoted paths"));
        }

        // Git drops the first folder of a header path whatever it is called, and takes rename
        // and copy paths as written, so the path checked here must be the one Git will use.
        let path = match (prefixed, path.strip_prefix("a/").or_else(|| path.strip_prefix("b/"))) {
            (true, Some(path)) => path,
            (true, None) => return Err(denied("Patch paths must start with a/ or b/")),
            (false, _) => path,
        };

        file_at(policy, path, workspace)?;
    }

    Ok(())
}
