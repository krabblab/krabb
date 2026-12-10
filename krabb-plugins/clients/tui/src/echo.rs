//! How a streamed reply is echoed without repeating its final text.

/// The daemon's routing tool, whose step sends the acknowledgement.
pub(super) const ROUTING: &str = "task_classify";

/// The progress lines shown since the last streamed text, and streamed text held back while it
/// may only repeat one. A provider can stream the plan it also sent as a progress update, which
/// would otherwise show the same line twice until the turn ends.
#[derive(Default)]
pub(super) struct Echo {
    pub(super) progress: Vec<String>,
    /// The progress lines that text has moved past. The acknowledgement can overtake the text
    /// streamed before it, so its line is one of these when its own step arrives.
    passed: Vec<String>,
    held: String,
    repeated: bool,
}

impl Echo {
    /// The part of TEXT to show: nothing while the streamed text so far may still repeat a
    /// progress line, the rest once it has repeated one whole, and everything held once it
    /// differs. The space after a repeat goes too, so the reply still starts the draft. Once text
    /// shows, later text is the reply itself, so it is never taken for a repeat.
    pub(super) fn shown(&mut self, text: &str) -> String {
        let text = if self.repeated { text.trim_start() } else { text };

        if text.is_empty() {
            return String::new();
        }

        self.repeated = false;

        if self.progress.is_empty() {
            return text.to_owned();
        }

        self.held.push_str(text);

        let start = self.held.trim_start();

        // A line counts as repeated only once a space or a line break follows it, so a reply that
        // merely starts with the same word keeps it.
        for (index, line) in self.progress.iter().enumerate() {
            let line = line.trim();

            let Some(rest) = start.strip_prefix(line).filter(|_| !line.is_empty()) else {
                continue;
            };

            if rest.is_empty() {
                return String::new();
            }

            if !rest.starts_with(char::is_whitespace) {
                continue;
            }

            let rest = rest.trim_start().to_owned();

            self.progress.remove(index);
            self.held.clear();
            self.repeated = rest.is_empty();

            if !rest.is_empty() {
                self.progress.clear();
                self.passed.clear();
            }

            return rest;
        }

        if self.progress.iter().any(|line| line.trim().starts_with(start)) {
            return String::new();
        }

        self.passed.append(&mut self.progress);
        std::mem::take(&mut self.held)
    }

    /// The text still held when the reply ends, unless it was a whole progress line.
    pub(super) fn finish(&mut self) -> String {
        let held = std::mem::take(&mut self.held);
        let repeated = self.progress.iter().any(|line| line.trim() == held.trim());

        if repeated { String::new() } else { held }
    }

    /// Forgets the held text, since a tool step ends that text, and the step's progress lines
    /// unless KEPT: the acknowledgement's own step can follow its line, which the reply may
    /// still repeat, also after the text that step ends has moved past it.
    pub(super) fn step(&mut self, kept: bool) {
        if kept {
            self.progress.append(&mut self.passed);
        } else {
            self.progress.clear();
            self.passed.clear();
        }

        self.held.clear();
        self.repeated = false;
    }
}

/// The text that completes a streamed answer. A final answer that replaces the stream starts its
/// own paragraph, since a terminal cannot take back text it already printed.
pub(super) fn final_reply_suffix(streamed: &str, final_text: &str) -> String {
    match krabb_core::types::continuation(streamed, final_text) {
        Some(suffix) => suffix.to_owned(),
        None if streamed.is_empty() => final_text.to_owned(),
        None => format!("\n\n{final_text}"),
    }
}
