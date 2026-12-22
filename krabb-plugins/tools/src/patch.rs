//! Checks that every path a patch touches stays inside the workspace.

use super::*;

/// The old and new line counts of a hunk header such as `@@ -3,2 +3 @@`, where a missing count
/// is one line. Only the exact form Git reads counts: Git skips any other line, so what follows
/// it would be a file header to Git while it was content here.
pub(super) fn hunk(line: &str) -> Option<(usize, usize)> {
    let (old, rest) = line.strip_prefix("@@ -")?.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;

    Some((count(old)?, count(new)?))
}

/// The line count of one side of a hunk header, written `start` or `start,count`.
fn count(range: &str) -> Option<usize> {
    // A number parser alone would also take a sign, which Git does not.
    let number = |text: &str| {
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());

        digits.then(|| text.parse::<usize>().ok()).flatten()
    };

    match range.split_once(',') {
        Some((start, count)) => number(start).and(number(count)),
        None => number(range).map(|_| 1),
    }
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

/// NAME when it holds no space of any kind. Git reads a name with spaces whole, so checking
/// only its first word would check another path than the one Git writes.
fn plain(name: &str) -> krabb_core::Result<&str> {
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(spaced());
    }

    Ok(name)
}

fn spaced() -> krabb_core::Error {
    denied("Patch file names must not contain spaces")
}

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

            let (Some(from), Some(to), None) = (parts.next(), parts.next(), parts.next()) else {
                return Err(spaced());
            };

            paths.extend([(from, true), (to, true)]);
        } else if let Some(value) = line.strip_prefix("--- ").or_else(|| line.strip_prefix("+++ "))
        {
            // Git ends these names at a tab, where a date may follow.
            let name = value.split_once('\t').map_or(value, |(name, _)| name);

            paths.push((plain(name)?, true));
        } else if let Some(value) = PATCH_MOVES.iter().find_map(|prefix| line.strip_prefix(prefix))
        {
            paths.push((plain(value)?, false));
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
