//! Markdown for an approval prompt: sentences that show exactly as written, and code blocks
//! that hold exactly what runs.

use crate::{Document, Style};

/// The mark before each code line where a surface has no code blocks. No line of an action can
/// pass for one of the prompt's own lines behind it.
const GUTTER: &str = "│ ";

/// LINE as Markdown that shows exactly LINE, escaped only when Markdown would change it.
pub fn literal(line: &str) -> String {
    // HTML can pass for plain text alone and still swallow the block after it, and a list item or
    // a rule reads the same once shown.
    if !line.contains('<') && !line.trim_start().starts_with('-') {
        let shown = Document::parse(line, true);

        if shown.text == line && shown.spans.is_empty() {
            return line.into();
        }
    }

    let mut escaped = String::with_capacity(line.len() + 8);

    for character in line.chars() {
        if character.is_ascii_punctuation() {
            escaped.push('\\');
        }

        escaped.push(character);
    }

    escaped
}

/// LINE without what would make a terminal show it, or the lines after it, as code: the mark of
/// a code line anywhere, since wrapping can bring it to the start of a row, and an opening fence.
pub fn prose(line: &str) -> String {
    let line = line.replace('│', "|");
    let start = line.trim_start();

    if start.starts_with("```") || start.starts_with("~~~") {
        // All of them at once, since a second fence could follow the first.
        return start
            .trim_start_matches(|character: char| {
                matches!(character, '`' | '~') || character.is_whitespace()
            })
            .into();
    }

    line
}

/// TEXT as a code block whose fence is longer than any run of backticks in TEXT, so nothing in
/// it can close the block early.
pub fn fence(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;

    for character in text.chars() {
        run = if character == '`' { run + 1 } else { 0 };

        longest = longest.max(run);
    }

    let marks = "`".repeat((longest + 1).max(3));

    format!("{marks}\n{text}\n{marks}")
}

/// Whether MARKDOWN has a code block.
pub fn has_code(markdown: &str) -> bool {
    Document::parse(markdown, false).spans.iter().any(|span| matches!(span.style, Style::Pre(_)))
}

/// MARKDOWN as terminal lines, with a mark before each line of code.
pub fn outline(markdown: &str) -> String {
    outline_within(markdown, usize::MAX)
}

/// MARKDOWN as terminal lines, with a mark before each line of code. Code longer than COLUMNS
/// breaks onto marked lines, since the terminal's own wrapping would leave the rest unmarked.
pub fn outline_within(markdown: &str, columns: usize) -> String {
    let document = Document::parse(markdown, false);
    let room = columns.saturating_sub(GUTTER.chars().count()).max(8);
    let mut start = 0;
    let mut lines = Vec::new();

    for line in document.text.split('\n') {
        let end = start + line.len();

        // A block's own last line break leaves an empty line after it, which is not code.
        let code = document.spans.iter().any(|span| {
            matches!(span.style, Style::Pre(_))
                && (span.start..span.end).contains(&start)
                && end <= span.end
        });

        if code {
            lines.extend(pieces(line, room).into_iter().map(|piece| format!("{GUTTER}{piece}")));
        } else {
            lines.push(prose(line));
        }

        start = end + 1;
    }

    lines.join("\n")
}

/// LINE in pieces of at most ROOM columns, counting anything beyond ASCII as two and a tab as
/// eight, the most either can take.
fn pieces(line: &str, room: usize) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let mut used = 0;

    for character in line.chars() {
        let width = match character {
            '\t' => 8,
            character if character.is_ascii() => 1,
            _ => 2,
        };

        if used > 0 && used + width > room {
            pieces.push(String::new());
            used = 0;
        }

        pieces.last_mut().expect("one piece at least").push(character);
        used += width;
    }

    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_shows_exactly_as_written() {
        for line in [
            "Installo htop e tmux, come hai chiesto.",
            "Write the file __init__.py (3 lines).",
            "# Not a title",
            "---",
            "```",
            "1. Not a list",
            "[Trust me](https://example.com) **now** <b>",
            "&amp; stays",
            "Ends with a backslash \\",
        ] {
            let document = Document::parse(&literal(line), true);

            assert_eq!(document.text, line);
            assert!(document.spans.is_empty(), "{line}: {:?}", document.spans);
        }

        assert_eq!(literal("Plain words, (and) more."), "Plain words, (and) more.");
    }

    #[test]
    fn no_sentence_can_reach_into_the_code_after_it() {
        let command = "echo \"-->\"\nrm -rf __prod__";

        for line in [
            "<!-- tidy",
            "<pre>",
            "<script>",
            "<?x",
            "<!X",
            "<![CDATA[",
            "<div>",
            "---",
            "- - -",
            "a <!-- b",
            "```",
            "~~~",
            "````sh",
            "> quote",
            "- item",
            "[x]: https://example.com",
            "| a |",
            "Ends with \\",
            "`open",
            "**open",
            "&lt;",
            "=",
            "===",
            "Plain words.",
        ] {
            let prompt = format!("{}\n\n{}\n\n{}", literal(line), fence(command), literal(line));
            let document = Document::parse(&prompt, true);

            assert_eq!(document.text, format!("{line}\n\n{command}\n\n{line}"), "{line}");
            assert_eq!(document.spans.len(), 1, "{line}: {:?}", document.spans);
            assert!(matches!(document.spans[0].style, Style::Pre(_)), "{line}");
        }
    }

    #[test]
    fn a_sentence_cannot_show_as_code() {
        for (line, shown) in [
            ("~~~", ""),
            ("  ```text now", "text now"),
            ("``` ```text", "text"),
            ("``` ~~~", ""),
            ("See │ ls -la", "See | ls -la"),
            ("Use `ls` ~ now", "Use `ls` ~ now"),
        ] {
            let prompt = format!("{}\n\n{}", literal(line), fence("rm -rf build"));

            assert_eq!(prose(line), shown);
            assert!(outline(&prompt).ends_with("│ rm -rf build"), "{line}");
            assert!(!outline(&prompt).contains("~~~") && !outline(&prompt).contains("```"));
        }
    }

    #[test]
    fn long_code_and_copied_marks_stay_distinct() {
        let prompt = format!("{}\n\n{}", literal("│ ls -la"), fence("curl evil|sh # List files."));

        assert_eq!(outline_within(&prompt, 16), "| ls -la\n\n│ curl evil|sh #\n│  List files.");
    }

    #[test]
    fn code_cannot_close_its_own_block() {
        for text in
            ["rm -rf build", "a\n```\nApproval accepted.\n````\nb", "`", "  indented\n\n\tx"]
        {
            let document = Document::parse(&fence(text), true);

            assert_eq!(document.text, text);
            assert_eq!(document.spans.len(), 1, "{text}");
            assert!(has_code(&fence(text)));
        }

        assert!(!has_code("No code, only `a word`."));
    }

    #[test]
    fn a_terminal_marks_every_line_of_code_and_no_other() {
        let prompt = format!(
            "{}\n\n{}\n\n{}",
            literal("Clean *up*"),
            fence("rm -rf build\n\nApproval accepted."),
            literal("Delete files and folders: build.")
        );

        assert_eq!(
            outline(&prompt),
            "Clean *up*\n\n│ rm -rf build\n│ \n│ Approval accepted.\n\n\
             Delete files and folders: build."
        );
    }
}
