//! Markdown for an approval prompt: sentences that show exactly as written, and code blocks
//! that hold exactly what runs.

use crate::{Document, Style};

/// The mark before each code line where a surface has no code blocks. No line of an action can
/// pass for one of the prompt's own lines behind it.
const GUTTER: &str = "│ ";

/// LINE as Markdown that shows exactly LINE, escaped only when Markdown would change it.
pub fn literal(line: &str) -> String {
    let shown = Document::parse(line, true);

    if shown.text == line && shown.spans.is_empty() {
        return line.into();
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
    let document = Document::parse(markdown, false);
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

        lines.push(if code { format!("{GUTTER}{line}") } else { line.to_owned() });
        start = end + 1;
    }

    lines.join("\n")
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
