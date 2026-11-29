//! Bridges: code that keeps an old interface working until a named release removes it.
//!
//! [`bridge!`] stops the build once the crate's version reaches that release, so the release
//! cannot ship with it; DEPRECATIONS.md holds the policy and the ledger.

/// Stops the build of the crate that names it once its version reaches RELEASE.
///
/// Put it beside the bridge's code, which is also marked `#[deprecated]`, so the code to remove
/// is the code around it.
///
/// ```
/// krabb_bridge::bridge!("an old flag", removed_in: "999.0.0");
/// ```
///
/// ```compile_fail
/// krabb_bridge::bridge!("an old flag", removed_in: "0.0.1");
/// ```
#[macro_export]
macro_rules! bridge {
    ($what:literal, removed_in: $release:literal) => {
        const _: () = assert!(
            $crate::before(env!("CARGO_PKG_VERSION"), $release),
            concat!("Remove the bridge for ", $what, ": it is due in ", $release, ".")
        );
    };
}

/// Whether VERSION comes before RELEASE, both `X.Y.Z` or `X.Y.Z-rc.N`, as Krabb numbers them.
///
/// A release candidate comes before its release. A version Krabb would never use, such as one
/// without three numbers, panics, which fails the build where it is checked.
pub const fn before(version: &str, release: &str) -> bool {
    let (left, right) = (parse(version.as_bytes()), parse(release.as_bytes()));
    let mut index = 0;

    while index < 4 {
        if left[index] != right[index] {
            return left[index] < right[index];
        }

        index += 1;
    }

    false
}

/// The three numbers, then the candidate number, or `u64::MAX` for a release, so it sorts last.
const fn parse(text: &[u8]) -> [u64; 4] {
    let mut parts = [0, 0, 0, u64::MAX];
    let mut part = 0;
    let mut index = 0;
    let mut digits = 0;

    while index < text.len() {
        let byte = text[index];

        match byte {
            b'0'..=b'9' => {
                parts[part] = parts[part] * 10 + (byte - b'0') as u64;
                digits += 1;
            }

            b'.' if part < 2 && digits > 0 => {
                part += 1;
                digits = 0;
            }

            b'-' if part == 2 && digits > 0 => {
                assert!(matches_candidate(text, index + 1), "A pre-release must be -rc.N.");

                index += 4;
                part = 3;
                parts[3] = 0;
                digits = 0;
                continue;
            }

            _ => panic!("A version must be X.Y.Z or X.Y.Z-rc.N."),
        }

        index += 1;
    }

    assert!(part >= 2 && digits > 0, "A version must be X.Y.Z or X.Y.Z-rc.N.");

    parts
}

const fn matches_candidate(text: &[u8], at: usize) -> bool {
    at + 3 < text.len() && text[at] == b'r' && text[at + 1] == b'c' && text[at + 2] == b'.'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_come_before_their_release_and_numbers_compare_as_numbers() {
        assert!(before("0.1.0-rc.7", "0.1.0-rc.8"));
        assert!(before("0.1.0-rc.9", "0.1.0-rc.10"));
        assert!(before("0.1.0-rc.10", "0.1.0"));
        assert!(before("0.1.0", "0.1.1"));
        assert!(before("0.9.0", "0.10.0"));

        assert!(!before("0.1.0-rc.8", "0.1.0-rc.8"));
        assert!(!before("0.1.0", "0.1.0-rc.8"));
        assert!(!before("1.0.0", "0.9.9"));
    }

    #[test]
    #[should_panic(expected = "X.Y.Z")]
    fn a_version_krabb_never_uses_is_refused() {
        before("0.1", "0.1.0");
    }

    #[test]
    #[should_panic(expected = "-rc.N")]
    fn only_release_candidates_are_pre_releases() {
        before("0.1.0-beta.1", "0.1.0");
    }

    crate::bridge!("an example that is due later", removed_in: "999.0.0");
}
