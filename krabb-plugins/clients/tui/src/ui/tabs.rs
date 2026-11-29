//! Sessions open as tabs: what a key or `/tab` asks for, each tab's mark, the bar, and the
//! file that reopens them.

use std::path::Path;

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// The most tabs open at once, numbered 0 to 9.
pub(super) const LIMIT: usize = 10;

const SAVED_LIMIT: u64 = 16 * 1024;

/// What a key, a click, or `/tab` asks the loop to do with tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Request {
    /// Open a tab: a new session, or the named one.
    New(Option<String>),
    /// Close the tab with this number, or the current one.
    Close(Option<usize>),
    Next,
    Previous,
    /// Switch to the tab with this number.
    Go(usize),
    /// Switch to the tab whose session has this name.
    Named(String),
}

/// Reads `/tab` and its arguments; `None` for any other line.
pub(super) fn parse(line: &str) -> Option<Result<Request, String>> {
    let rest = line.trim().strip_prefix("/tab")?;

    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }

    let mut words = rest.split_whitespace();
    let first = words.next();
    let second = words.next().map(str::to_owned);

    if words.next().is_some() {
        return Some(Err(USAGE.into()));
    }

    let request = match (first, second) {
        (Some("new"), name) => Request::New(name),
        (Some("close"), None) => Request::Close(None),
        (Some("close"), Some(number)) => match number.parse() {
            Ok(number) => Request::Close(Some(number)),
            Err(_) => return Some(Err(USAGE.into())),
        },

        (Some("next"), None) => Request::Next,
        (Some("prev" | "previous"), None) => Request::Previous,
        (Some(word), None) => match word.parse() {
            Ok(number) => Request::Go(number),
            Err(_) => Request::Named(word.to_owned()),
        },

        _ => return Some(Err(USAGE.into())),
    };

    Some(Ok(request))
}

pub(super) const USAGE: &str = "Use /tab new [session], close [n], next, prev, <n>, or <name>.";

/// How a tab looks in the bar: what its session is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mark {
    #[default]
    Idle,
    Working,
    /// A reply arrived while the tab was in the background.
    Reply,
    Approval,
}

impl Mark {
    fn symbol(self) -> &'static str {
        match self {
            Self::Idle => " ",
            Self::Working => "…",
            Self::Reply => "•",
            Self::Approval => "!",
        }
    }
}

/// One tab in the bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Label {
    pub name: String,
    pub mark: Mark,
}

/// The bar: one cell per tab, `n name mark ×`, and where each number and close mark sits.
pub(super) fn bar(
    labels: &[Label],
    current: usize,
    area: Rect,
) -> (Line<'static>, Vec<(Rect, String)>) {
    let mut spans = Vec::new();
    let mut hits = Vec::new();
    let mut column = area.x;

    // Names shrink as tabs are added, so ten of them still fit an ordinary window.
    let share = usize::from(area.width) / labels.len().max(1);
    let limit = share.saturating_sub(7).clamp(3, 18);

    for (number, label) in labels.iter().enumerate() {
        let name = truncated(&label.name, limit);
        let text = format!(" {number} {name} {} ", label.mark.symbol());
        let width = unicode_width::UnicodeWidthStr::width(text.as_str()) as u16;

        let style = if number == current {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default()
        };

        hits.push((Rect::new(column, area.y, width, 1), format!("/tab {number}")));
        spans.push(Span::styled(text, style));
        column += width;

        hits.push((Rect::new(column, area.y, 1, 1), format!("/tab close {number}")));
        spans.push(Span::styled("×", style.add_modifier(Modifier::DIM)));
        column += 1;
    }

    (Line::from(spans), hits)
}

fn truncated(name: &str, limit: usize) -> String {
    if name.chars().count() <= limit {
        return name.to_owned();
    }

    let mut kept = name.chars().take(limit - 1).collect::<String>();

    kept.push('…');
    kept
}

/// The sessions open as tabs and the current one, as the last TUI left them.
#[derive(Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(super) struct Saved {
    pub sessions: Vec<String>,
    pub current: usize,
}

pub(super) fn load(path: &Path) -> Option<Saved> {
    let bytes = krabb_file::load(path, SAVED_LIMIT).ok()??;
    let saved: Saved = serde_json::from_slice(&bytes).ok()?;

    (!saved.sessions.is_empty() && saved.sessions.len() <= LIMIT).then_some(saved)
}

pub(super) fn save(path: &Path, saved: &Saved) -> std::io::Result<()> {
    krabb_file::save(path, serde_json::to_vec(saved).map_err(std::io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_commands_read_their_arguments() {
        assert_eq!(parse("/tab new"), Some(Ok(Request::New(None))));
        assert_eq!(parse("/tab new tui-a"), Some(Ok(Request::New(Some("tui-a".into())))));
        assert_eq!(parse("/tab close"), Some(Ok(Request::Close(None))));
        assert_eq!(parse("/tab close 3"), Some(Ok(Request::Close(Some(3)))));
        assert_eq!(parse("/tab next"), Some(Ok(Request::Next)));
        assert_eq!(parse("/tab prev"), Some(Ok(Request::Previous)));
        assert_eq!(parse("/tab 4"), Some(Ok(Request::Go(4))));
        assert_eq!(parse("/tab work"), Some(Ok(Request::Named("work".into()))));
        assert_eq!(parse("/tabs"), None);
        assert_eq!(parse("/model"), None);
        assert!(matches!(parse("/tab"), Some(Err(_))));
        assert!(matches!(parse("/tab close x"), Some(Err(_))));
        assert!(matches!(parse("/tab new a b"), Some(Err(_))));
    }

    #[test]
    fn the_bar_numbers_each_tab_and_places_its_click_targets() {
        let labels = [
            Label { name: "main".into(), mark: Mark::Idle },
            Label { name: "work".into(), mark: Mark::Approval },
        ];

        let (line, hits) = bar(&labels, 1, Rect::new(0, 0, 80, 1));
        let (narrow, _) = bar(&labels, 0, Rect::new(0, 0, 20, 1));
        let narrow = narrow.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert_eq!(narrow, " 0 ma…   × 1 wo… ! ×");
        let text = line.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

        assert_eq!(text, " 0 main   × 1 work ! ×");
        assert_eq!(hits[0], (Rect::new(0, 0, 10, 1), "/tab 0".into()));
        assert_eq!(hits[1], (Rect::new(10, 0, 1, 1), "/tab close 0".into()));
        assert_eq!(hits[2].1, "/tab 1");
    }

    #[test]
    fn saved_tabs_reopen_only_when_valid() {
        let path = std::env::temp_dir().join(format!("krabb-tabs-{}.json", std::process::id()));
        let saved = Saved { sessions: vec!["tui-a".into(), "tui-b".into()], current: 1 };

        save(&path, &saved).unwrap();

        assert_eq!(load(&path), Some(saved));

        let many = Saved { sessions: vec!["tui".into(); LIMIT + 1], current: 0 };

        save(&path, &many).unwrap();

        assert_eq!(load(&path), None);

        std::fs::remove_file(path).unwrap();
    }
}
