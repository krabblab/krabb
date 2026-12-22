//! Lays the transcript out in rows: messages, rails, code blocks, and help.

use super::*;

#[cfg(test)]
pub(super) fn wrap_transcript(transcript: &str, name: &str, width: u16) -> Vec<Line<'static>> {
    wrap_transcript_layout(transcript, name, width).0.lines
}

#[cfg(test)]
pub(super) fn wrap_transcript_layout(
    transcript: &str,
    name: &str,
    width: u16,
) -> (Rows, Vec<MessageLayout>) {
    let layout = layout_transcript(transcript, name, width, None, false);
    let rows = Rows { lines: layout.rows, marks: layout.marks, links: layout.links };

    (rows, layout.messages)
}

/// Rows of an earlier layout that a new one can move instead of wrapping again, found by
/// the hash of the text each block of rows shows.
struct Reuse {
    rows: Vec<Line<'static>>,
    marks: Vec<Mark>,
    links: Vec<Link>,
    blocks: HashMap<u64, Vec<Range<usize>>>,
}

impl Reuse {
    pub(super) fn new(layout: TranscriptLayout) -> Self {
        let mut blocks = HashMap::<u64, Vec<Range<usize>>>::new();

        for (hash, rows) in layout.blocks.into_iter().rev() {
            blocks.entry(hash).or_default().push(rows);
        }

        Self { rows: layout.rows, marks: layout.marks, links: layout.links, blocks }
    }

    /// Moves the rows that showed the text hashed as HASH, if an earlier layout had them.
    pub(super) fn take(&mut self, hash: u64) -> Option<Rows> {
        let range = self.blocks.get_mut(&hash)?.pop()?;
        let first = self.links.partition_point(|link| link.row < range.start);
        let last = self.links.partition_point(|link| link.row < range.end);

        let links = self.links[first..last]
            .iter()
            .map(|link| Link { row: link.row - range.start, ..link.clone() })
            .collect();

        Some(Rows {
            lines: self.rows[range.clone()].iter_mut().map(std::mem::take).collect(),
            marks: self.marks[range].to_vec(),
            links,
        })
    }
}

fn hash_of(parts: &[&str], flags: (bool, bool)) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();

    parts.hash(&mut hasher);
    flags.hash(&mut hasher);
    hasher.finish()
}

/// Wraps TRANSCRIPT for WIDTH columns. Each message whose text PREVIOUS already wrapped at
/// the same width keeps its rows, so a streamed reply re-wraps only itself. STRIP removes
/// colors from the rows it wraps.
pub(super) fn layout_transcript(
    transcript: &str,
    name: &str,
    width: u16,
    previous: Option<TranscriptLayout>,
    strip: bool,
) -> TranscriptLayout {
    let mut reuse = previous.filter(|layout| layout.width == width).map(Reuse::new);
    let mut rows = Rows::default();
    let mut blocks = Vec::new();
    let mut messages = Vec::new();
    let mut wrapped = 0;

    let mut place = |rows: &mut Rows, hash: u64, wrap: &dyn Fn() -> Rows| {
        let start = rows.len();

        let block = reuse.as_mut().and_then(|reuse| reuse.take(hash)).unwrap_or_else(|| {
            let mut block = wrap();

            wrapped += 1;

            if strip {
                strip_transcript_colors(&mut block.lines);
            }

            block
        });

        rows.append(block);
        blocks.push((hash, start..rows.len()));
    };

    if width > 0 && transcript.is_empty() {
        rows.hidden(Line::styled(
            "No messages in this session yet.",
            Style::default().fg(Color::DarkGray),
        ));
    }

    let lines = if width == 0 { Vec::new() } else { transcript.lines().collect::<Vec<_>>() };

    let columns = usize::from(width);
    let offset = |line: &str| line.as_ptr() as usize - transcript.as_ptr() as usize;
    let mut index = 0;

    while index < lines.len() {
        let line = lines[index];

        if let Some((title, is_user, is_system)) = message_title(line, name) {
            index += 1;

            let body_start = index;
            let mut open_fence = None;

            while index < lines.len() {
                if let Some((character, length)) = open_fence {
                    if is_closing_code_fence(lines[index], character, length) {
                        open_fence = None;
                    } else if is_timestamped_message_title(lines[index], name) {
                        break;
                    }

                    index += 1;
                    continue;
                }

                if let Some((character, length, _)) = opening_code_fence(lines[index]) {
                    open_fence = Some((character, length));
                    index += 1;
                    continue;
                }

                if message_title(lines[index], name).is_some() {
                    break;
                }

                index += 1;
            }

            let mut body_end = index;

            while body_end > body_start && lines[body_end - 1].is_empty() {
                body_end -= 1;
            }

            let title_range = offset(line)..offset(line) + line.len();

            let body = if body_end > body_start {
                let last = lines[body_end - 1];

                offset(lines[body_start])..offset(last) + last.len()
            } else {
                title_range.end..title_range.end
            };

            let start = rows.len();
            let hash = hash_of(&[title, &transcript[body.clone()]], (is_user, is_system));
            let body_lines = &lines[body_start..body_end];

            place(&mut rows, hash, &|| {
                wrap_rail_message(title, body_lines, name, columns, is_user, is_system, false)
            });

            messages.push(MessageLayout {
                rows: start..rows.len(),
                title: title_range,
                body,
                is_user,
                is_system,
            });

            if index < lines.len() {
                rows.text(Line::raw(""), Joint::Break);

                while index < lines.len() && lines[index].is_empty() {
                    index += 1;
                }
            }

            continue;
        }

        place(&mut rows, hash_of(&[line], (false, false)), &|| {
            wrap_transcript_line(line, name, columns)
        });

        index += 1;
    }

    TranscriptLayout {
        generation: 0,
        width,
        rows: rows.lines,
        marks: rows.marks,
        links: rows.links,
        messages,
        blocks,
        wrapped,
        hovered_message: None,
        hovered_rows: None,
    }
}

/// Wraps one message from the transcript on its own, as `wrap_transcript_layout` would.
pub(super) fn wrap_message(
    transcript: &str,
    name: &str,
    width: u16,
    message: &MessageLayout,
    show_timestamp: bool,
) -> Rows {
    let body = transcript[message.body.clone()].lines().collect::<Vec<_>>();

    wrap_rail_message(
        &transcript[message.title.clone()],
        &body,
        name,
        usize::from(width),
        message.is_user,
        message.is_system,
        show_timestamp,
    )
}

pub(super) fn hovered_message_at<'a>(
    position: Option<(u16, u16)>,
    area: Rect,
    scroll_offset: usize,
    message_rows: impl IntoIterator<Item = &'a Range<usize>>,
) -> Option<usize> {
    let (column, row) = position?;

    if !area.contains((column, row).into()) {
        return None;
    }

    let transcript_row = scroll_offset.saturating_add(usize::from(row.saturating_sub(area.y)));

    message_rows.into_iter().position(|rows| rows.contains(&transcript_row))
}

pub(super) fn strip_transcript_colors(rows: &mut [Line<'static>]) {
    for row in rows {
        for span in &mut row.spans {
            span.style = Style { fg: None, bg: None, underline_color: None, ..span.style };
        }
    }
}

/// An invisible mark put before a body line that reads as a message title, so text from a
/// model, a tool, or another chat never opens a message of its own under "You" or "System".
pub(super) const SHIELD: char = '\u{2060}';

/// TEXT with every line that reads as a message title shielded. FRESH says whether TEXT starts
/// a line. A last line still arriving is shielded when it could yet become a title, since the
/// rest of it comes in a later piece.
pub(super) fn shield(text: &str, name: &str, mut fresh: bool) -> String {
    let mut shielded = String::with_capacity(text.len());

    for piece in text.split_inclusive('\n') {
        let complete = piece.ends_with('\n');
        let line = piece.trim_end_matches(['\n', '\r']);

        let titled =
            if complete { message_title(line, name).is_some() } else { opens_title(line, name) };

        if fresh && titled {
            shielded.push(SHIELD);
        }

        shielded.push_str(piece);
        fresh = complete;
    }

    shielded
}

fn opens_title(line: &str, name: &str) -> bool {
    ["You", "System", name].into_iter().any(|title| {
        let stamped = format!("{title} | ");

        stamped.starts_with(line) || line.starts_with(&stamped)
    })
}

pub(super) fn message_title<'a>(line: &'a str, name: &str) -> Option<(&'a str, bool, bool)> {
    if line == "You" || line.starts_with("You | ") {
        Some((line, true, false))
    } else if line == "System" || line.starts_with("System | ") {
        Some((line, false, true))
    } else if line == name || line.starts_with(&format!("{name} | ")) {
        Some((line, false, false))
    } else {
        None
    }
}

fn is_timestamped_message_title(line: &str, name: &str) -> bool {
    let Some((title, _, _)) = message_title(line, name) else {
        return false;
    };

    let Some((_, timestamp)) = title.split_once(" | ") else {
        return false;
    };

    let Some((date, time)) = timestamp.split_once(" at ") else {
        return false;
    };

    date.len() == 10
        && date.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 4 | 7) { byte == b'-' } else { byte.is_ascii_digit() }
        })
        && time.len() == 5
        && time
            .bytes()
            .enumerate()
            .all(|(index, byte)| if index == 2 { byte == b':' } else { byte.is_ascii_digit() })
}

fn actor_heading(
    title: &str,
    is_user: bool,
    is_system: bool,
    show_timestamp: bool,
) -> Vec<(String, Style)> {
    let (actor, timestamp) = title.split_once(" | ").unwrap_or((title, ""));

    let actor_color = if is_system {
        Color::DarkGray
    } else if is_user {
        Color::Reset
    } else {
        ACCENT_COLOR
    };

    let actor_style = if is_user {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(actor_color).add_modifier(Modifier::BOLD)
    };

    let actor_style = actor_style.add_modifier(Modifier::ITALIC);
    let metadata_style = Style::default().fg(Color::DarkGray).add_modifier(Modifier::ITALIC);

    let mut heading = vec![(actor.to_owned(), actor_style)];

    if show_timestamp && !timestamp.is_empty() {
        heading.push((format!(", {timestamp}"), metadata_style));
    }

    heading
}

fn wrap_rail_message(
    title: &str,
    body: &[&str],
    name: &str,
    width: usize,
    is_user: bool,
    is_system: bool,
    show_timestamp: bool,
) -> Rows {
    if width < 5 {
        let (actor, timestamp) = title.split_once(" | ").unwrap_or((title, ""));

        let heading = if show_timestamp && !timestamp.is_empty() {
            format!("{actor}, {timestamp}")
        } else {
            actor.to_owned()
        };

        let mut rows = wrap_transcript_line(&heading, name, width);

        rows.hide();
        rows.append(wrap_message_body(body, name, width, !is_user && !is_system));

        if !is_system {
            rows.marks.iter_mut().for_each(|mark| mark.action = None);
        }

        return rows;
    }

    let heading = actor_heading(title, is_user, is_system, show_timestamp);
    let heading_text = heading.iter().map(|(text, _)| text.as_str()).collect::<String>();
    let message_width = max_message_width(&heading_text, width);
    let content_width = message_width.saturating_sub(2).max(1);

    let rail_style = if is_system {
        Color::DarkGray
    } else if is_user {
        Color::Reset
    } else {
        ACCENT_COLOR
    };

    let rail_style = Style::default().fg(rail_style);
    let mut rows = wrap_styled_segments(&heading, content_width);

    rows.hide();
    rows.append(wrap_message_body(body, name, content_width, !is_user && !is_system));
    rows.indent(2);

    if !is_system {
        rows.marks.iter_mut().for_each(|mark| mark.action = None);
    }

    for line in &mut rows.lines {
        line.spans.insert(0, Span::styled("▌ ", rail_style));
    }

    rows
}

pub(super) fn wrap_message_body(body: &[&str], name: &str, width: usize, rich: bool) -> Rows {
    let mut rows = Rows::default();
    let mut index = 0;

    while index < body.len() {
        if let Some((character, length, info)) = opening_code_fence(body[index]) {
            index += 1;

            let code_start = index;

            while index < body.len() && !is_closing_code_fence(body[index], character, length) {
                index += 1;
            }

            rows.append(wrap_code_block(&body[code_start..index], &info, width));

            if index < body.len() {
                index += 1;
            }

            continue;
        }

        if rich && !body[index].is_empty() {
            let start = index;

            index += 1;

            while index < body.len() && opening_code_fence(body[index]).is_none() {
                index += 1;
            }

            let mut end = index;

            while end > start && body[end - 1].is_empty() {
                end -= 1;
            }

            rows.append(rich::render(&body[start..end].join("\n"), width));

            for _ in end..index {
                rows.text(Line::raw(""), Joint::Break);
            }
        } else {
            rows.append(wrap_transcript_line(body[index], name, width));
            index += 1;
        }
    }

    rows
}

/// How the typewriter reveals text that opens a link or a table.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum RevealStep {
    /// These many bytes at once, the whole link or table.
    Whole(usize),
    /// Nothing yet, since the rest may still arrive.
    Wait,
    /// The next character alone, as plain text.
    Plain,
}

/// How to reveal AHEAD, the queued text, when it opens a link or, at a LINE_START, a table.
/// Typing out `[label](https://…` or a table whose columns widen with each row reads as broken
/// markup, so each appears whole once it is complete, or once MORE text can no longer arrive.
pub(super) fn reveal_step(ahead: &str, line_start: bool, more: bool) -> RevealStep {
    let unfinished = || {
        if more && ahead.len() < REVEAL_LOOKAHEAD { RevealStep::Wait } else { RevealStep::Plain }
    };

    if line_start && ahead.starts_with('|') {
        let mut end = 0;

        for line in ahead.split_inclusive('\n') {
            if !line.starts_with('|') {
                return RevealStep::Whole(end);
            }

            end += line.len();
        }

        return match unfinished() {
            RevealStep::Plain if !more => RevealStep::Whole(ahead.len()),
            step => step,
        };
    }

    if !ahead.starts_with('[') {
        return RevealStep::Plain;
    }

    let Some(close) = ahead.find(']') else {
        let label = &ahead[1..];

        return if label.contains('\n') || label.len() > LINK_LABEL_LIMIT {
            RevealStep::Plain
        } else {
            unfinished()
        };
    };

    let label = &ahead[1..close];
    let rest = &ahead[close + 1..];

    if label.contains('\n') || label.len() > LINK_LABEL_LIMIT {
        return RevealStep::Plain;
    }

    if rest.is_empty() {
        return unfinished();
    }

    let Some(target) = rest.strip_prefix('(') else {
        return RevealStep::Plain;
    };

    match target.find(|character: char| character == ')' || character.is_whitespace()) {
        Some(end) if target[end..].starts_with(')') => RevealStep::Whole(close + 2 + end + 1),
        Some(_) => RevealStep::Plain,
        None => unfinished(),
    }
}

pub(super) fn opening_code_fence(line: &str) -> Option<(char, usize, String)> {
    let leading_spaces = line.bytes().take_while(|byte| *byte == b' ').count();

    if leading_spaces > 3 {
        return None;
    }

    let fence = &line[leading_spaces..];
    let character = fence.chars().next()?;

    if character != '`' && character != '~' {
        return None;
    }

    let length = fence.chars().take_while(|candidate| *candidate == character).count();

    if length < 3 {
        return None;
    }

    let info = fence[length..].trim();

    if character == '`' && info.contains('`') {
        return None;
    }

    Some((character, length, code_language(info)))
}

fn code_language(info: &str) -> String {
    let language = info.split_whitespace().next().unwrap_or_default();

    let language = language
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '+' | '.' | '#' | '-')
        })
        .take(24)
        .collect::<String>();

    if language.is_empty() { "code".into() } else { language }
}

pub(super) fn is_closing_code_fence(line: &str, character: char, minimum_length: usize) -> bool {
    let leading_spaces = line.bytes().take_while(|byte| *byte == b' ').count();

    if leading_spaces > 3 {
        return false;
    }

    let fence = &line[leading_spaces..];
    let length = fence.chars().take_while(|candidate| *candidate == character).count();

    length >= minimum_length && fence[length..].trim().is_empty()
}

pub(super) fn wrap_code_block(lines: &[&str], language: &str, width: usize) -> Rows {
    let lines = lines.iter().map(|line| rich::visible(line)).collect::<Vec<_>>();

    if width < 8 {
        let mut rows = wrap_transcript_line(&format!("[{language}]"), "", width);

        rows.hide();

        for line in &lines {
            rows.append(wrap_transcript_line(line, "", width));
        }

        return rows;
    }

    let border_style = Style::default().fg(ACCENT_COLOR);
    let header_style = Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD);
    let code_style = Style::default().fg(Color::Reset);
    let inner_width = width.saturating_sub(4);
    let label = truncate_display_width(language, width.saturating_sub(5));
    let header = format!("┌─ {label} ");
    let header_width = UnicodeWidthStr::width(header.as_str());

    let mut rows = Rows::default();

    rows.hidden(Line::from(vec![
        Span::styled(header, header_style),
        Span::styled("─".repeat(width.saturating_sub(header_width + 1)), border_style),
        Span::styled("┐", border_style),
    ]));

    let shown = lines.iter().map(String::as_str).collect::<Vec<_>>();
    let highlighting = highlight::Language::detect(language, &shown);
    let mut state = highlight::State::default();

    for line in &lines {
        let pieces = highlight::pieces(highlighting, &mut state, line);

        for (index, (spans, fragment_width)) in
            wrap_code_line(line, &pieces, inner_width).into_iter().enumerate()
        {
            let padding = " ".repeat(inner_width.saturating_sub(fragment_width));
            let joint = if index == 0 { Joint::Break } else { Joint::Glue };

            let mark = Mark {
                skip: 2,
                width: fragment_width.min(usize::from(u16::MAX)) as u16,
                joint,
                action: None,
            };

            let mut row = vec![Span::styled("│ ", border_style)];

            row.extend(spans);
            row.push(Span::styled(padding, code_style));
            row.push(Span::styled(" │", border_style));
            rows.push(Line::from(row), mark);
        }
    }

    rows.hidden(Line::from(vec![Span::styled(
        format!("└{}┘", "─".repeat(width - 2)),
        border_style,
    )]));

    rows
}

fn truncate_display_width(text: &str, width: usize) -> String {
    let mut result = String::new();
    let mut columns = 0;

    for grapheme in text.graphemes(true) {
        let grapheme_width = UnicodeWidthStr::width(grapheme);

        if columns + grapheme_width > width {
            break;
        }

        result.push_str(grapheme);
        columns += grapheme_width;
    }

    result
}

/// Wraps LINE by grapheme into rows of WIDTH columns, keeping each piece's style, and
/// returns each row's spans and width.
fn wrap_code_line(
    line: &str,
    pieces: &[(Range<usize>, Style)],
    width: usize,
) -> Vec<(Vec<Span<'static>>, usize)> {
    let mut rows = Vec::new();
    let mut spans = Vec::new();
    let mut columns = 0;

    for (range, style) in pieces {
        let mut fragment = String::new();

        for grapheme in line[range.clone()].graphemes(true) {
            let grapheme_width = UnicodeWidthStr::width(grapheme);

            if columns > 0 && columns + grapheme_width > width {
                if !fragment.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut fragment), *style));
                }

                rows.push((std::mem::take(&mut spans), columns));
                columns = 0;
            }

            fragment.push_str(grapheme);
            columns += grapheme_width;
        }

        if !fragment.is_empty() {
            spans.push(Span::styled(fragment, *style));
        }
    }

    if !spans.is_empty() || rows.is_empty() {
        rows.push((spans, columns));
    }

    rows
}

fn max_message_width(title: &str, width: usize) -> usize {
    let title_width = UnicodeWidthStr::width(title);
    let available = if width >= 32 { width.saturating_mul(4) / 5 } else { width };

    available.max(title_width.saturating_add(2).min(width))
}

struct TranscriptLineBuilder {
    width: usize,
    columns: usize,
    just_wrapped: bool,
    joint: Joint,
    rows: Rows,
    spans: Vec<Span<'static>>,
    fragment: String,
    fragment_style: Style,
}

impl TranscriptLineBuilder {
    pub(super) fn new(width: usize) -> Self {
        Self {
            width: width.max(1),
            columns: 0,
            just_wrapped: false,
            joint: Joint::Break,
            rows: Rows::default(),
            spans: Vec::new(),
            fragment: String::new(),
            fragment_style: Style::default(),
        }
    }

    pub(super) fn push(&mut self, text: &str, style: Style) {
        for grapheme in text.graphemes(true) {
            let grapheme_width = UnicodeWidthStr::width(grapheme);

            if self.columns > 0 && self.columns + grapheme_width > self.width {
                self.finish_row();
            }

            if !self.fragment.is_empty() && style != self.fragment_style {
                self.flush_fragment();
            }

            self.fragment_style = style;
            self.fragment.push_str(grapheme);
            self.columns += grapheme_width;
            self.just_wrapped = false;

            if self.columns >= self.width {
                self.finish_row();
            }
        }
    }

    fn flush_fragment(&mut self) {
        if !self.fragment.is_empty() {
            self.spans.push(Span::styled(std::mem::take(&mut self.fragment), self.fragment_style));
        }
    }

    fn finish_row(&mut self) {
        self.flush_fragment();

        self.rows.text(Line::from(std::mem::take(&mut self.spans)), self.joint);
        self.columns = 0;
        self.just_wrapped = true;
        self.joint = Joint::Glue;
    }

    pub(super) fn finish(mut self) -> Rows {
        self.flush_fragment();

        if !self.spans.is_empty() || self.rows.lines.is_empty() {
            self.rows.text(Line::from(self.spans), self.joint);
        }

        self.rows
    }
}

pub(super) fn wrap_styled_segments(segments: &[(String, Style)], width: usize) -> Rows {
    let mut builder = TranscriptLineBuilder::new(width);
    let mut spaces = Vec::<(String, Style)>::new();
    let mut word = Vec::<(String, Style)>::new();

    let flush_word = |builder: &mut TranscriptLineBuilder,
                      spaces: &mut Vec<(String, Style)>,

                      word: &mut Vec<(String, Style)>| {
        if word.is_empty() {
            return;
        }

        let spaces_width =
            spaces.iter().map(|(text, _)| UnicodeWidthStr::width(text.as_str())).sum::<usize>();

        let word_width =
            word.iter().map(|(text, _)| UnicodeWidthStr::width(text.as_str())).sum::<usize>();

        if builder.just_wrapped {
            if !spaces.is_empty() {
                builder.joint = Joint::Space;
            }

            spaces.clear();
        } else if builder.columns > 0 && builder.columns + spaces_width + word_width > builder.width
        {
            builder.finish_row();
            builder.joint = Joint::Space;
            spaces.clear();
        } else {
            for (text, style) in spaces.drain(..) {
                builder.push(&text, style);
            }
        }

        for (text, style) in word.drain(..) {
            builder.push(&text, style);
        }
    };

    for (text, style) in segments {
        for grapheme in text.graphemes(true) {
            if grapheme.chars().all(char::is_whitespace) {
                flush_word(&mut builder, &mut spaces, &mut word);
                spaces.push((grapheme.to_owned(), *style));
            } else {
                word.push((grapheme.to_owned(), *style));
            }
        }
    }

    flush_word(&mut builder, &mut spaces, &mut word);

    for (text, style) in spaces {
        builder.push(&text, style);
    }

    builder.finish()
}

/// The mark an approval puts before each line of the action it shows.
const CODE_MARK: &str = "│ ";

/// CODE wrapped with its mark on every row, so no part of an action passes for the prompt's own
/// words.
fn wrap_code(code: &str, width: usize) -> Rows {
    let columns = UnicodeWidthStr::width(CODE_MARK);
    let room = width.saturating_sub(columns).max(1);
    let mut rows = wrap_styled_segments(&[(code.to_owned(), Style::default())], room);
    let columns = columns as u16;

    for (index, (line, mark)) in rows.lines.iter_mut().zip(&mut rows.marks).enumerate() {
        line.spans.insert(0, Span::raw(CODE_MARK));

        if index == 0 {
            mark.width = mark.width.saturating_add(columns);
        } else {
            mark.skip = mark.skip.saturating_add(columns);
        }
    }

    rows
}

pub(super) fn wrap_transcript_line(line: &str, name: &str, width: usize) -> Rows {
    if line.is_empty() {
        let mut rows = Rows::default();

        rows.text(Line::raw(""), Joint::Break);
        return rows;
    }

    if let Some(code) = line.strip_prefix(CODE_MARK) {
        return wrap_code(code, width);
    }

    let segments = if line == "You" || line.starts_with("You | ") {
        vec![(line.to_owned(), Style::default().add_modifier(Modifier::BOLD))]
    } else if line.starts_with(&format!("{name} | ")) || line == name {
        vec![(line.to_owned(), Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD))]
    } else if line == "System" || line.starts_with("System | ") {
        vec![(line.to_owned(), Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD))]
    } else if let Some((label, usage)) = line.split_once(": ")
        && label == "Usage"
    {
        vec![
            ("Usage: ".to_owned(), Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)),
            (usage.to_owned(), Style::default().add_modifier(Modifier::BOLD)),
        ]
    } else if let Some((command, description)) = help_command_segments(line) {
        return wrap_help_command(command, description, width);
    } else if is_help_heading(line)
        || line == "Commands:"
        || line.starts_with("Conditional Commands")
        || line.starts_with("Conditional commands")
        || line == "Session commands:"
        || line == "Sessions:"
        || line.starts_with("Sessions | ")
        || line.starts_with("Plugins (")
    {
        vec![(line.to_owned(), Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD))]
    } else if line.starts_with("Session not found") {
        vec![(line.to_owned(), Style::default().fg(ACCENT_COLOR))]
    } else if let Some((label, value)) = line.split_once(": ")
        && matches!(label, "Tool" | "Arguments" | "Command" | "Action" | "Approve" | "Deny")
    {
        let value_style = match label {
            "Tool" => Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD),
            "Action" => Style::default(),
            _ => Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD),
        };

        let clickable = ACTION_LABELS.contains(&label) && labelled(label, value);
        let label = format!("{label}: ");
        let start = UnicodeWidthStr::width(label.as_str()).min(usize::from(u16::MAX)) as u16;

        let mut rows = wrap_styled_segments(
            &[(label, Style::default().fg(Color::DarkGray)), (value.to_owned(), value_style)],
            width,
        );

        if clickable && rows.len() == 1 {
            rows.marks[0].action = Some(start);
        }

        return rows;
    } else if line.starts_with("Krabb terminal.") {
        vec![(line.to_owned(), Style::default().fg(Color::DarkGray))]
    } else {
        vec![(line.to_owned(), Style::default())]
    };

    wrap_styled_segments(&segments, width)
}

fn is_help_heading(line: &str) -> bool {
    matches!(
        line,
        "Commands:"
            | "Options:"
            | "Notes:"
            | "Timing:"
            | "History options:"
            | "Session commands:"
            | "Model commands:"
            | "Input history commands:"
    )
}

pub(super) fn wrap_help_command(command: &str, description: &str, width: usize) -> Rows {
    let command_style = Style::default().add_modifier(Modifier::BOLD);

    let description_style = Style::default().fg(Color::DarkGray);
    let gap_width = description.chars().take_while(|character| character.is_whitespace()).count();

    let indent = UnicodeWidthStr::width(command).saturating_add(gap_width);

    if indent >= width {
        return wrap_styled_segments(
            &[(command.to_owned(), command_style), (description.to_owned(), description_style)],
            width,
        );
    }

    let description = description.trim_start();

    let mut lines = vec![Line::from(vec![
        Span::styled(command.to_owned(), command_style),
        Span::styled(" ".repeat(gap_width), description_style),
    ])];

    let mut row_width = indent;

    for word in description.split_whitespace() {
        let word_width = UnicodeWidthStr::width(word);

        if row_width > indent && row_width.saturating_add(1).saturating_add(word_width) <= width {
            lines
                .last_mut()
                .expect("help row exists")
                .spans
                .push(Span::styled(format!(" {word}"), description_style));

            row_width += word_width + 1;
        } else if row_width == indent && indent.saturating_add(word_width) <= width {
            lines
                .last_mut()
                .expect("help row exists")
                .spans
                .push(Span::styled(word.to_owned(), description_style));

            row_width += word_width;
        } else {
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(word.to_owned(), description_style),
            ]));

            row_width = indent.saturating_add(word_width);
        }
    }

    let mut rows = Rows::default();
    let indent = indent.min(usize::from(u16::MAX)) as u16;

    for (index, line) in lines.into_iter().enumerate() {
        if index == 0 {
            rows.text(line, Joint::Break);
        } else {
            let width = (line.width().min(usize::from(u16::MAX)) as u16).saturating_sub(indent);

            rows.push(line, Mark { skip: indent, width, joint: Joint::Space, action: None });
        }
    }

    rows
}

pub(super) fn help_command_segments(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();

    if indent == 0 {
        return None;
    }

    // Lines such as a plugin tree start with a wide character like `├`, so the search starts
    // after the first character's bytes, not after one byte.
    let start = indent + trimmed.chars().next()?.len_utf8();

    if start >= line.len() {
        return None;
    }

    let gap = line[start..]
        .match_indices("  ")
        .map(|(index, _)| start + index)
        .find(|index| *index > start)?;

    Some((&line[..gap], &line[gap..]))
}
