//! The composer: its title, its hints, and how the typed input wraps.

use super::*;

/// The composer's title: its first hint names what Enter does now, so it takes the accent when
/// THEMED, and the other hints stay quiet.
const SEND: (&str, &str) = ("Enter", "Send");

const NEW_LINE: (&str, &str) = ("Ctrl+O", "New Line");

/// Windows terminals keep Ctrl+V for their own text paste, so it never reaches Krabb there;
/// both keys attach an image everywhere, and the hint names the one that works.
#[cfg(windows)]
const IMAGE: (&str, &str) = ("Alt+V", "Image");

#[cfg(not(windows))]
const IMAGE: (&str, &str) = ("Ctrl+V", "Image");

/// The list shown above the composer that takes the keys instead of the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Popup {
    None,
    Approval,
    Commands,
}

/// The composer's mode, named in its top rule, and the keys that act in it.
fn composer_state(app: &App, popup: Popup) -> (String, Vec<(&'static str, &'static str)>) {
    if app.exiting {
        return ("Exiting Krabb…".into(), Vec::new());
    }

    if app.statusline_picker {
        let keys = vec![("↑/↓", "Move"), ("Space", "Toggle"), ("Enter", "Save"), ("Esc", "Cancel")];

        return ("Statusline".into(), keys);
    }

    if let Some(menu) = &app.menu {
        return (menu.title.clone(), menu.keys());
    }

    if app.compaction_active {
        return ("Compacting Conversation…".into(), Vec::new());
    }

    // An open approval ignores Esc, so it offers only the keys that answer it.
    if popup == Popup::Approval {
        return ("Approval".into(), vec![("←/→", "Choose"), ("Enter", "Select")]);
    }

    let stop = if app.generation_active {
        ("Esc", "Interrupt")
    } else if app.session_working {
        ("Ctrl+C", "Quit")
    } else {
        ("Esc", "Quit")
    };

    if popup == Popup::Commands {
        return ("Command".into(), vec![("↑/↓", "Move"), ("Enter", "Choose"), stop]);
    }

    ("Message".into(), vec![SEND, NEW_LINE, IMAGE, stop])
}

/// The composer's top rule: a short rule, the mode, then each key in bold before its action, so
/// the keys read as keys to press.
pub(super) fn composer_title(app: &App, popup: Popup, rule: Style) -> Line<'static> {
    let (label, keys) = composer_state(app, popup);
    let themed = app.theme_enabled;

    let style = |style: Style| if themed { style } else { Style::default() };

    let label_style = Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD);

    // The terminal's own foreground, since the rule's dim color would otherwise carry over.
    let key_style = Style::default().fg(Color::Reset).add_modifier(Modifier::BOLD);
    let action_style = Style::default().fg(Color::Gray);

    let mut spans = vec![Span::styled("─ ", rule), Span::styled(label, style(label_style))];

    for (index, (key, action)) in keys.into_iter().enumerate() {
        let separator = if index == 0 { "  " } else { " · " };

        spans.push(Span::styled(separator, style(action_style)));
        spans.push(Span::styled(key, style(key_style)));
        spans.push(Span::styled(format!(" {action}"), style(action_style)));
    }

    spans.push(Span::raw(" "));

    Line::from(spans)
}

pub(super) fn generation_status_line(text: &str, elapsed: Duration) -> Line<'static> {
    let (message, suffix) = text.split_once("  |  ").unwrap_or((text, ""));
    let base_style = Style::default().fg(ACCENT_COLOR);
    let chars = message.chars().collect::<Vec<_>>();
    let phase = (elapsed.as_millis() / 40) as usize;
    let glow_center = phase as isize % (chars.len() + 32) as isize - 16;

    let mut spans = chars
        .into_iter()
        .enumerate()
        .map(|(index, character)| {
            let distance = (index as isize - glow_center).unsigned_abs();

            // The glow brightens Coral toward (255, 150, 90) so it never turns yellow.
            let strength = 16usize.saturating_sub(distance);
            let green = 111 + (39 * strength / 16) as u8;
            let blue = 44 + (46 * strength / 16) as u8;

            let color = Color::Rgb(255, green, blue);
            let style = if distance <= 16 { Style::default().fg(color) } else { base_style };

            Span::styled(character.to_string(), style)
        })
        .collect::<Vec<_>>();

    if !suffix.is_empty() {
        spans.push(Span::styled(format!(" · {suffix}"), Style::default().fg(Color::Gray)));
    }

    Line::from(spans)
}

pub(super) const PROMPT: &str = "▌ ";

pub(super) const PROMPT_WIDTH: u16 = 2;

/// The input as drawn: rows that wrap by character and the cursor's column and row in them.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct InputView {
    pub(super) rows: Vec<String>,
    pub(super) cursor: (u16, u16),
    pub(super) starts: Vec<usize>,
}

/// Lays INPUT out in WIDTH columns, each row behind the prompt bar so the bar spans the input.
pub(super) fn input_view(input: &[char], cursor: usize, width: u16) -> InputView {
    let width = usize::from(width.saturating_sub(PROMPT_WIDTH).max(1));

    let mut rows = vec![String::new()];
    let mut starts = vec![0];
    let mut column = 0_usize;
    let mut position = None;

    for index in 0..=input.len() {
        let character = input.get(index).copied();

        let character_width = match character {
            Some('\n') | None => 0,
            Some(character) => UnicodeWidthChar::width(character).unwrap_or(0),
        };

        let overflows = column + character_width > width;

        let cursor_at_full_row =
            index == cursor && matches!(character, Some('\n') | None) && column >= width;

        if column > 0 && (overflows || cursor_at_full_row) {
            rows.push(String::new());
            starts.push(index);
            column = 0;
        }

        if index == cursor {
            position = Some((column, rows.len() - 1));
        }

        match character {
            Some('\n') => {
                rows.push(String::new());
                starts.push(index + 1);
                column = 0;
            }

            Some(character) => {
                rows.last_mut().expect("rows start with one row").push(character);
                column += character_width;
            }

            None => {}
        }
    }

    let (column, row) = position.unwrap_or((column, rows.len() - 1));

    let rows = rows.into_iter().map(|row| format!("{PROMPT}{row}")).collect();

    let column = column.saturating_add(usize::from(PROMPT_WIDTH));

    InputView {
        rows,
        cursor: (column.min(u16::MAX as usize) as u16, row.min(u16::MAX as usize) as u16),
        starts,
    }
}

/// The position in INPUT, laid out around CURSOR in WIDTH columns as `input_view` does, that a
/// click at COLUMN after the prompt on ROW reaches: the character there, or the end of the row.
pub(super) fn input_index(
    input: &[char],
    cursor: usize,
    width: u16,
    column: u16,
    row: usize,
) -> usize {
    let starts = input_view(input, cursor, width).starts;

    let row = row.min(starts.len() - 1);
    let end = starts.get(row + 1).copied().unwrap_or(input.len());
    let mut reached = 0;

    for (index, &character) in input.iter().enumerate().take(end).skip(starts[row]) {
        if character == '\n' {
            return index;
        }

        reached += UnicodeWidthChar::width(character).unwrap_or(0);

        if reached > usize::from(column) {
            return index;
        }
    }

    end
}
