use std::time::Duration;

use unicode_width::UnicodeWidthStr;

use super::{
    App, GENERATION_MESSAGES, INPUT_HISTORY_LIMIT, STATUSLINE_SCROLL_INTERVAL, ScrollState,
    StatuslineOptions, TuiPreferences, draw, generation_status_line, handle_event, input_view,
    interrupt_generation, labelled, marquee_statusline, render_statusline, save_preferences,
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color, text::Line};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

use super::*;

mod commands;
mod engine;
mod input;
mod menu;
mod replies;
mod sessions;
mod transcript;
