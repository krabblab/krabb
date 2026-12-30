//! The brand color in the terminals that Krabb writes to.

/// Coral, the brand accent.
pub const CORAL: (u8, u8, u8) = (255, 111, 44);

/// `#FF5F00`, the nearest to Coral of the 256 standard colors.
pub const NEAREST: u8 = 202;

/// Whether the terminal shows any color, and not only the 256 standard ones.
///
/// One that knows only those, such as the Terminal of macOS before version 26, may read the
/// numbers of any other color as something else.
pub fn knows_every_color() -> bool {
    // Every console of Windows that shows colors knows all of them, and none says so.
    cfg!(windows) || says_every_color(&std::env::var("COLORTERM").unwrap_or_default())
}

/// The escape that starts bold text in Coral.
pub fn accent() -> String {
    let (red, green, blue) = CORAL;

    if knows_every_color() {
        format!("\x1b[1;38;2;{red};{green};{blue}m")
    } else {
        format!("\x1b[1;38;5;{NEAREST}m")
    }
}

fn says_every_color(says: &str) -> bool {
    matches!(says, "truecolor" | "24bit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_terminal_that_says_so_knows_every_color() {
        assert!(says_every_color("truecolor") && says_every_color("24bit"));

        for says in ["", "yes", "256color"] {
            assert!(!says_every_color(says), "{says}");
        }
    }
}
