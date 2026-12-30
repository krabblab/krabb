//! Draws each frame: the transcript, the pickers, the notice, and the queue.

use super::*;

pub(super) fn draw(frame: &mut ratatui::Frame<'_>, app: &mut App) {
    let input_text = app.input.iter().collect::<String>();
    let input_width = frame.area().width;
    let input_view = input_view(&app.input, app.cursor, input_width);

    let input_content_rows = input_view.rows.len();
    let input_rows = input_content_rows.clamp(1, INPUT_MAX_ROWS);
    app.input_scroll.set_extent(input_content_rows, input_rows);

    let approvals = app.approval_prompts().unwrap_or_default();
    let suggestions = command_suggestions(&input_text, &app.command_options);
    let popup_rows = if app.statusline_picker {
        STATUSLINE_ITEMS.len().min(u16::MAX as usize) as u16
    } else if let Some(menu) = &app.menu {
        menu.rows(input_width)
    } else if !approvals.is_empty() {
        3
    } else if let Some(items) = suggestions.as_ref() {
        items.len().min(7) as u16
    } else {
        waiting_rows(app, frame.area().width).len() as u16
    };

    let is_working = app.generation_active
        || app.compaction_active
        || app.session_working
        || app.running_command.is_some();

    // The working indicator sits right above the composer, so it needs no gap of its own.
    let composer_gap = if is_working { 0 } else { COMPOSER_GAP_ROWS };

    let picker_gap = if popup_rows > 0 { COMPOSER_GAP_ROWS } else { 0 };

    if app.input_cursor_needs_visibility {
        app.input_scroll.ensure_visible(usize::from(input_view.cursor.1));
        app.input_cursor_needs_visibility = false;
    }

    let input_scroll = app.input_scroll.offset.min(u16::MAX as usize) as u16;

    // The bar appears once a second tab opens, so a single session looks as it always has.
    let (bar_area, main_area) = if app.tab_labels.len() > 1 {
        // A short window keeps its rows for the conversation rather than the gap under the bar.
        let gap = u16::from(frame.area().height >= BAR_GAP_HEIGHT);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(gap), Constraint::Min(1)])
            .split(frame.area());

        (Some(rows[0]), rows[2])
    } else {
        (None, frame.area())
    };

    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(composer_gap),
            Constraint::Length(popup_rows),
            Constraint::Length(picker_gap),
            Constraint::Length(input_rows as u16 + 2),
            Constraint::Length(1),
        ])
        .split(main_area);

    let transcript_width = areas[0].width;
    let content_height = areas[0].height;
    let indicator_height = if is_working { content_height.min(2) } else { 0 };

    let transcript_height = content_height.saturating_sub(indicator_height) as usize;

    app.refresh_transcript_layout(transcript_width);

    let statusline_text = render_statusline(app);
    let footer_style =
        if app.theme_enabled { Style::default().fg(Color::DarkGray) } else { Style::default() };

    let transcript_area =
        Rect::new(areas[0].x, areas[0].y, areas[0].width, transcript_height as u16);

    app.transcript_area = Some(transcript_area);

    let border_style =
        if app.theme_enabled { Style::default().fg(Color::DarkGray) } else { Style::default() };

    let popup = if !approvals.is_empty() {
        Popup::Approval
    } else if suggestions.is_some() {
        Popup::Commands
    } else {
        Popup::None
    };

    let title = composer_title(app, popup, border_style);

    // An empty conversation shows what is left to set up, or that no provider is installed.
    let opening = match app.open_steps() {
        Some(steps) => Some(menu::checklist_lines(steps, app.theme_enabled)),

        None => (app.transcript.is_empty() && !app.startup_notice.is_empty())
            .then(|| app.startup_notice.lines().map(|line| Line::raw(line.to_owned())).collect()),
    };

    let layout = app.transcript_layout.as_mut().expect("layout was refreshed");

    let hovered_message = if app.pointer.selecting() {
        None
    } else {
        hovered_message_at(
            app.mouse_position,
            transcript_area,
            app.transcript_scroll.offset,
            layout.messages.iter().map(|message| &message.rows),
        )
    };

    if layout.hovered_message != hovered_message {
        layout.hovered_rows = hovered_message.map(|index| {
            let mut rows = wrap_message(
                &app.transcript,
                &app.name,
                transcript_width,
                &layout.messages[index],
                true,
            );

            if !app.theme_enabled {
                strip_transcript_colors(&mut rows.lines);
            }

            rows
        });

        layout.hovered_message = hovered_message;
    }

    let (before, hovered, after) = match (layout.hovered_message, &layout.hovered_rows) {
        (Some(index), Some(hovered)) => {
            let range = layout.messages[index].rows.clone();

            (..range.start, Some(hovered), range.end..)
        }

        _ => (..layout.rows.len(), None, layout.rows.len()..),
    };

    let after_start = after.start;
    let hovered_lines = hovered.map_or(&[][..], |rows| rows.lines.as_slice());
    let hovered_marks = hovered.map_or(&[][..], |rows| rows.marks.as_slice());
    let total_rows = before.end + hovered_lines.len() + layout.rows[after.clone()].len();

    app.transcript_scroll.set_extent(total_rows, transcript_height);

    let size = (transcript_area.width, transcript_area.height);

    // A resize wraps the rows again, so the message moves until the person does something else.
    if let Some(found) = app.target_at.as_mut().filter(|found| {
        found.shown.is_none() || (app.target.is_some() && found.shown != Some(size))
    }) {
        let at = found.start.saturating_sub(app.transcript_trimmed);

        let row = layout
            .messages
            .iter()
            .find(|message| message.title.end > at)
            .map_or(0, |message| message.rows.start);

        app.transcript_scroll.show_from(row);
        found.shown = Some(size);
    }

    let start = app.transcript_scroll.offset;

    let visible_rows = layout.rows[before]
        .iter()
        .chain(hovered_lines)
        .chain(&layout.rows[after.clone()])
        .skip(start)
        .take(transcript_height)
        .collect::<Vec<_>>();

    let visible_marks = layout.marks[before]
        .iter()
        .chain(hovered_marks)
        .chain(&layout.marks[after])
        .skip(start)
        .take(transcript_height)
        .copied()
        .collect::<Vec<_>>();

    let mut hits = pointer::transcript_hits(&visible_rows, &visible_marks, transcript_area);

    hits.retain(|hit| action_live(&approvals, &hit.command));

    let transcript = TranscriptViewport { rows: &visible_rows };

    let (cursor_x, cursor_y) = input_view.cursor;
    let input_starts = input_view.starts;
    let input_lines = input_view
        .rows
        .into_iter()
        .map(|row| match row.strip_prefix(PROMPT).filter(|_| app.theme_enabled) {
            Some(rest) => Line::from(vec![
                Span::styled(PROMPT, Style::default().fg(ACCENT_COLOR)),
                Span::raw(rest.to_owned()),
            ]),

            None => Line::from(row),
        })
        .collect::<Vec<_>>();

    let input = Paragraph::new(input_lines).scroll((input_scroll, 0)).block(
        Block::default()
            .border_type(BorderType::Plain)
            .borders(Borders::TOP | Borders::BOTTOM)
            .border_style(border_style)
            .title(title),
    );

    let footer_text = format!(" | {} | /help for commands", app.name);

    let footer_width = UnicodeWidthStr::width(footer_text.as_str()).min(u16::MAX as usize) as u16;

    let footer_areas = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(footer_width)])
        .split(areas[5]);

    let statusline_elapsed =
        app.statusline_started.map_or(Duration::ZERO, |started| started.elapsed());

    let statusline_offset =
        (statusline_elapsed.as_millis() / STATUSLINE_SCROLL_INTERVAL.as_millis()) as usize;

    let statusline = Paragraph::new(marquee_statusline(
        &statusline_text,
        footer_areas[0].width as usize,
        statusline_offset,
    ))
    .style(footer_style);

    let footer_line = if app.theme_enabled {
        Line::from(vec![
            Span::raw(" | "),
            Span::styled(app.name.clone(), Style::default().fg(ACCENT_COLOR)),
            Span::raw(" | /help for commands"),
        ])
    } else {
        Line::raw(footer_text)
    };

    let footer = Paragraph::new(footer_line).alignment(Alignment::Right).style(footer_style);

    match opening {
        Some(lines) => {
            let opening = Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false });

            frame.render_widget(opening, transcript_area);
        }

        None => frame.render_widget(transcript, transcript_area),
    }

    if app.hyperlinks {
        let shown = before.end..before.end + hovered_lines.len();

        let links = layout
            .links
            .iter()
            .filter_map(|link| {
                let row = if link.row < before.end {
                    link.row
                } else if link.row >= after_start {
                    link.row - after_start + shown.end
                } else {
                    return None;
                };

                Some((row, link))
            })
            .chain(
                hovered
                    .into_iter()
                    .flat_map(|rows| &rows.links)
                    .map(|link| (link.row + shown.start, link)),
            );

        for (row, link) in links {
            if let Some(y) = row.checked_sub(start).filter(|y| *y < transcript_height) {
                rich::hyperlink(frame.buffer_mut(), transcript_area, y as u16, link);
            }
        }
    }

    if let Some((first, last)) = app.pointer.selection.and_then(Selection::cells) {
        selection::highlight(
            frame.buffer_mut(),
            transcript_area,
            start,
            &layout.marks,
            first,
            last,
        );
    }

    if is_working && content_height > 0 {
        let started = if app.compaction_active {
            app.compaction_started
        } else if app.generation_active {
            app.generation_started
        } else {
            app.running_command.as_ref().map(|(_, started)| *started)
        };

        let elapsed_label =
            started.map_or_else(|| "0s".into(), |started| format_elapsed(started.elapsed()));

        let text = if app.compaction_active {
            format!("{}  |  {elapsed_label}", app.compaction_message)
        } else if app.generation_active {
            // The composer's key line already offers Esc, so only a requested stop is named.
            let message =
                if app.interrupt_requested { "Stopping…" } else { app.generation_message };

            format!("{message}  |  {elapsed_label}")
        } else if let Some((name, _)) = &app.running_command {
            format!("Krabb is running {name}  |  {elapsed_label}")
        } else {
            "Krabb is working in this session  |  waiting for the turn to finish".into()
        };

        let elapsed = started.map_or_else(
            || {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
            },
            |started| started.elapsed(),
        );

        let line = generation_status_line(&text, elapsed);

        let indicator_area = Rect::new(
            areas[0].x,
            areas[0].y.saturating_add(areas[0].height.saturating_sub(1)),
            areas[0].width,
            1,
        );

        frame.render_widget(Paragraph::new(line), indicator_area);
    }

    if popup_rows > 0 {
        let popup_area = areas[2];

        if app.statusline_picker {
            let selected = app.statusline_selection.min(STATUSLINE_ITEMS.len().saturating_sub(1));
            app.statusline_selection = selected;

            let items = STATUSLINE_ITEMS
                .iter()
                .enumerate()
                .map(|(index, (label, item))| {
                    let style = if index == selected && app.theme_enabled {
                        Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
                    } else if index == selected {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };

                    let rail_style = if app.theme_enabled {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default()
                    };

                    let checked = if statusline_item_enabled(app.statusline_draft, item) {
                        "[x]"
                    } else {
                        "[ ]"
                    };

                    ListItem::new(Line::from(vec![
                        Span::styled("▌ ", rail_style),
                        Span::styled(format!("{checked} {label}"), style),
                    ]))
                })
                .collect::<Vec<_>>();

            frame.render_widget(List::new(items), popup_area);
        } else if let Some(menu) = &app.menu {
            app.menu_fits = menu.draw(frame, popup_area, app.theme_enabled);
        } else if !approvals.is_empty() {
            let summary = app.issued.get(&approvals[0]).map(|issued| issued.summary.clone());
            let rows =
                approval_picker(&approvals[0], summary, app.approval_selection, app.theme_enabled);

            let rail_style = if app.theme_enabled {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default()
            };

            let rows = rows
                .into_iter()
                .map(|mut row| {
                    row.spans.insert(0, Span::styled("▌ ", rail_style));

                    row
                })
                .collect::<Vec<_>>();

            if let Some(choices) = rows.get(2).filter(|_| popup_area.height > 2) {
                let id = &approvals[0];

                let labels =
                    [("Approve", format!("/approve {id}")), ("Deny", format!("/deny {id}"))];

                hits.extend(pointer::label_hits(
                    choices,
                    popup_area.x,
                    popup_area.y.saturating_add(2),
                    &labels,
                ));
            }

            let popup = Paragraph::new(rows);

            frame.render_widget(popup, popup_area);
        } else if let Some(suggestions) = suggestions {
            let selected = app.command_selection.min(suggestions.len().saturating_sub(1));
            app.command_selection = selected;
            let first = selected.saturating_sub(6);

            let command_width = app
                .command_options
                .iter()
                .map(|(command, _)| UnicodeWidthStr::width(*command))
                .max()
                .unwrap_or(26)
                .max(26);

            let items = suggestions
                .iter()
                .enumerate()
                .skip(first)
                .take(7)
                .map(|(index, (command, description))| {
                    let style = if index == selected && app.theme_enabled {
                        Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
                    } else if index == selected {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };

                    let rail_style = if app.theme_enabled {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default()
                    };

                    ListItem::new(Line::from(vec![
                        Span::styled("▌ ", rail_style),
                        Span::styled(format!("{command:<command_width$}  "), style),
                        Span::styled(
                            *description,
                            if app.theme_enabled {
                                Style::default().fg(Color::DarkGray)
                            } else {
                                Style::default()
                            },
                        ),
                    ]))
                })
                .collect::<Vec<_>>();

            let popup = List::new(items);

            frame.render_widget(popup, popup_area);
        } else {
            let style = if app.theme_enabled {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default()
            };

            let rows = waiting_rows(app, frame.area().width)
                .into_iter()
                .map(|row| Line::from(vec![Span::styled("▌ ", style), Span::styled(row, style)]))
                .collect::<Vec<_>>();

            frame.render_widget(Paragraph::new(rows), popup_area);
        }
    }

    frame.render_widget(input, areas[4]);
    frame.render_widget(statusline, footer_areas[0]);
    frame.render_widget(footer, footer_areas[1]);

    if !app.theme_enabled {
        for cell in &mut frame.buffer_mut().content {
            cell.fg = Color::Reset;
            cell.bg = Color::Reset;
            cell.underline_color = Color::Reset;
        }
    }

    let input_area = areas[4];
    app.input_area = Some(input_area);

    if let Some(range) = app.pointer.selection.and_then(Selection::characters) {
        pointer::highlight_input(
            frame.buffer_mut(),
            input_area,
            &app.input,
            &input_starts,
            usize::from(input_scroll),
            range,
        );
    }

    if let Some(area) = bar_area {
        let (line, targets) = tabs::bar(&app.tab_labels, app.current_tab, area, app.theme_enabled);

        frame.render_widget(Paragraph::new(line), area);

        hits.extend(targets.into_iter().map(|(area, command)| pointer::Hit { area, command }));
    }

    app.pointer.hits = hits;
    app.pointer.hovered =
        if app.pointer.dragging() { None } else { app.pointer.hit(app.mouse_position) };

    if let Some(hit) = app.pointer.hovered.map(|index| &app.pointer.hits[index]) {
        pointer::emphasize(frame.buffer_mut(), hit);
    }

    draw_notice(frame, app, input_area);

    if !is_working {
        let cursor_position = (
            input_area.x.saturating_add(cursor_x),
            input_area.y.saturating_add(1).saturating_add(
                cursor_y.saturating_sub(input_scroll).min(input_rows.saturating_sub(1) as u16),
            ),
        );

        if input_area.contains(cursor_position.into()) {
            frame.set_cursor_position(cursor_position);
        }
    }
}

/// What stands above the input: why a found message is not on screen, then the queue.
fn waiting_rows(app: &App, width: u16) -> Vec<String> {
    let mut rows = Vec::new();

    if !app.missed.is_empty() {
        rows.extend(menu::Menu::wrapped(&app.missed, width));
    }

    rows.extend(queue_rows(&app.queue));
    rows
}

/// Shows the first queued messages with their positions, and how many more wait after them.
fn queue_rows(queue: &[crate::queue::Queued]) -> Vec<String> {
    let shown = if queue.len() > QUEUE_ROWS { QUEUE_ROWS - 1 } else { queue.len() };

    let mut rows = queue
        .iter()
        .take(shown)
        .enumerate()
        .map(|(index, item)| format!("Queued {} · {}", index + 1, crate::queue::line(&item.text)))
        .collect::<Vec<_>>();

    if queue.len() > shown {
        rows.push(format!("{} more queued · /queue lists them", queue.len() - shown));
    }

    rows
}

/// Shows the last copy notice at the top right of the input area until it goes.
fn draw_notice(frame: &mut ratatui::Frame<'_>, app: &mut App, area: Rect) {
    let Some(notice) = &app.pointer.notice else {
        return;
    };

    let Some(shade) = notice.shade(Instant::now()) else {
        app.pointer.notice = None;
        return;
    };

    let style = match (shade, notice.failed) {
        (copy::Shade::Faint, _) => Style::default().fg(Color::DarkGray),
        (copy::Shade::Bright, true) => Style::default().add_modifier(Modifier::BOLD),

        (copy::Shade::Bright, false) => {
            Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
        }
    };

    let text =
        if notice.failed { format!(" {} ", notice.text) } else { format!(" ✓ {} ", notice.text) };

    let area = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height.min(1));

    frame.render_widget(Paragraph::new(text).style(style).alignment(Alignment::Right), area);
}

/// Whether VALUE is exactly the command its LABEL promises: `Approve` only `/approve <id>` and
/// `Deny` only `/deny <id>`, so text that mimics an action cannot click another one.
pub(super) fn labelled(label: &str, value: &str) -> bool {
    let verb = match label {
        "Approve" => "/approve ",
        "Deny" => "/deny ",
        _ => return false,
    };

    value
        .strip_prefix(verb)
        .is_some_and(|id| id.len() == 24 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Whether a clicked COMMAND can still run, given the APPROVALS that wait for an answer.
fn action_live(approvals: &[String], command: &str) -> bool {
    match command.split_once(' ') {
        Some(("/approve" | "/deny", id)) => approvals.iter().any(|pending| pending == id.trim()),
        _ => false,
    }
}
