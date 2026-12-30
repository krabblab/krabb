//! Draws the colors of the TUI in a terminal that knows only the 256 standard ones.

use ratatui::{buffer::Buffer, style::Color};

/// The levels that each of red, green, and blue has in the cube of colors 16 to 231.
const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// `#FF5F5F` is near to the glow of Coral by its numbers, but looks pink.
const PINK: u8 = 203;

/// Gives each cell of BUFFER the nearest standard colors.
pub(super) fn reduce(buffer: &mut Buffer) {
    for cell in &mut buffer.content {
        cell.fg = nearest(cell.fg);
        cell.bg = nearest(cell.bg);
    }
}

fn nearest(color: Color) -> Color {
    let Color::Rgb(red, green, blue) = color else {
        return color;
    };

    let cube = (0..216_u8).map(|at| {
        let level = |step: u8| LEVELS[usize::from(step % 6)];

        (16 + at, [level(at / 36), level(at / 6), level(at)])
    });

    let grays = (0..24_u8).map(|at| (232 + at, [8 + 10 * at; 3]));

    let distance = |shade: [u8; 3]| -> u32 {
        [red, green, blue]
            .into_iter()
            .zip(shade)
            .map(|(wanted, has)| u32::from(wanted.abs_diff(has)).pow(2))
            .sum()
    };

    cube.chain(grays)
        .filter(|(index, _)| *index != PINK)
        .min_by_key(|(_, shade)| distance(*shade))
        .map_or(color, |(index, _)| Color::Indexed(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_color_becomes_the_nearest_standard_one() {
        for (color, index) in [
            (super::super::ACCENT_COLOR, 202),
            (Color::Rgb(255, 150, 90), 209),
            (Color::Rgb(44, 46, 51), 236),
            (Color::Rgb(0, 0, 0), 16),
            (Color::Rgb(255, 255, 255), 231),
        ] {
            assert_eq!(nearest(color), Color::Indexed(index), "{color}");
        }
    }

    #[test]
    fn the_glow_of_coral_stays_orange() {
        for step in 0..=16_u8 {
            let glow = Color::Rgb(
                255,
                111 + (39 * u16::from(step) / 16) as u8,
                44 + (46 * u16::from(step) / 16) as u8,
            );

            assert!(matches!(nearest(glow), Color::Indexed(202 | 209)), "{glow}");
        }
    }

    #[test]
    fn the_colors_of_the_terminal_itself_stay() {
        for color in [Color::Reset, Color::Gray, Color::Red, Color::Indexed(7)] {
            assert_eq!(nearest(color), color);
        }
    }

    #[test]
    fn text_and_ground_change_and_letters_stay() {
        let mut buffer = Buffer::with_lines(["K"]);
        let cell = &mut buffer.content[0];

        cell.fg = super::super::ACCENT_COLOR;
        cell.bg = Color::Rgb(44, 46, 51);

        reduce(&mut buffer);

        let cell = &buffer.content[0];

        assert_eq!((cell.fg, cell.bg), (Color::Indexed(202), Color::Indexed(236)));
        assert_eq!(cell.symbol(), "K");
    }
}
