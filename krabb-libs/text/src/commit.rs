//! The Git commit a build came from, shown after its version as SemVer build metadata is.

/// VALUE when it names a commit: 7 to 40 lowercase hexadecimal digits.
pub fn valid(value: &str) -> Option<&str> {
    let length = value.len();

    let hexadecimal =
        value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));

    ((7..=40).contains(&length) && hexadecimal).then_some(value)
}

/// VERSION followed by its build's short commit, such as `0.1.0-rc.9 (1a2b3c4)`.
pub fn labeled(version: &str, commit: Option<&str>) -> String {
    match commit.and_then(valid) {
        Some(commit) => format!("{version} ({})", &commit[..7]),
        None => version.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_shows_the_short_commit_it_was_built_from() {
        assert_eq!(labeled("0.1.0-rc.9", Some("1a2b3c4")), "0.1.0-rc.9 (1a2b3c4)");

        assert_eq!(
            labeled("0.1.0", Some("1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d")),
            "0.1.0 (1a2b3c4)"
        );

        assert_eq!(labeled("0.1.0", None), "0.1.0");
    }

    #[test]
    fn only_a_commit_shaped_value_counts() {
        assert_eq!(valid("1a2b3c4"), Some("1a2b3c4"));

        for value in ["", "1a2b3c", "1A2B3C4", "main", "1a2b3c4 ", "1a2b3c4\n", &"a".repeat(41)] {
            assert_eq!(valid(value), None, "{value:?}");
        }
    }
}
