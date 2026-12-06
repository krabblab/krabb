//! One command reply that every channel and client shows the same way: a title, a tree of
//! branches, and a closing note, as text, as Markdown, or as structured data.

use serde::{Deserialize, Serialize};

use crate::tree::format_tree;

/// A reply built once by the host and rendered for each surface.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<Branch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One labeled branch with its details nested beneath it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Branch {
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

impl Branch {
    pub fn new(label: impl Into<String>, details: Vec<String>) -> Self {
        Self { label: label.into(), details }
    }
}

impl From<String> for Reply {
    fn from(text: String) -> Self {
        Self { title: Some(text), ..Self::default() }
    }
}

impl From<&str> for Reply {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl Reply {
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: Some(title.into()), ..Self::default() }
    }

    pub fn branch(mut self, label: impl Into<String>, details: Vec<String>) -> Self {
        self.branches.push(Branch::new(label, details));
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// The reply as plain text, with the tree drawn as the CLI and TUI draw theirs.
    pub fn text(&self) -> String {
        self.join(self.tree())
    }

    /// The reply as Markdown, with the tree in a code block so every platform keeps its
    /// alignment in a monospace font, and a plain-text reader still sees the same tree.
    pub fn markdown(&self) -> String {
        self.join(self.tree().map(|tree| format!("```\n{}\n```", fenced(&tree))))
    }

    /// The reply in parts whose Markdown fits LIMIT characters, split between whole branches;
    /// each part repeats the title, and the note closes the last. A branch longer than LIMIT
    /// stays whole, for the platform to split.
    pub fn parts(&self, limit: usize) -> Vec<Reply> {
        if self.markdown().chars().count() <= limit || self.branches.len() < 2 {
            return vec![self.clone()];
        }

        let mut parts = Vec::new();
        let mut part = Reply { title: self.title.clone(), ..Reply::default() };

        for branch in &self.branches {
            let mut grown = part.clone();

            grown.branches.push(branch.clone());

            // Measured with the note, so whichever part ends up last still fits.
            let measured = Reply { note: self.note.clone(), ..grown.clone() };

            if measured.markdown().chars().count() > limit && !part.branches.is_empty() {
                parts.push(part);

                part =
                    Reply { title: self.title.clone(), branches: vec![branch.clone()], note: None };
            } else {
                part = grown;
            }
        }

        part.note = self.note.clone();
        parts.push(part);
        parts
    }

    fn tree(&self) -> Option<String> {
        let entries = self
            .branches
            .iter()
            .map(|branch| {
                (line(&branch.label), branch.details.iter().map(|detail| line(detail)).collect())
            })
            .collect::<Vec<_>>();

        (!entries.is_empty()).then(|| format_tree(&entries))
    }

    fn join(&self, tree: Option<String>) -> String {
        [self.title.clone(), tree, self.note.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// TEXT on one line, since a value such as a memory can hold line breaks that would leave the
/// tree's later lines without their branches.
fn line(text: &str) -> String {
    text.split(['\r', '\n']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The longest line a code block shows, so one value cannot fill a message.
const LINE: usize = 400;

/// TREE safe inside a code block: values such as model or tool names come from outside, so a
/// backtick becomes a look-alike that cannot close the block, and long lines are clipped.
fn fenced(tree: &str) -> String {
    tree.lines()
        .map(|line| {
            let line = line.replace('`', "\u{2cb}");

            match line.char_indices().nth(LINE) {
                Some((end, _)) => format!("{}…", &line[..end]),
                None => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Reply {
        Reply::new("Krabb 0.2.0")
            .branch("Intelligence: openai / gpt", Vec::new())
            .branch("Conversation: idle, 2 messages", Vec::new())
            .note("Send /help for commands.")
    }

    #[test]
    fn draws_one_tree_as_text_and_inside_a_code_block_as_markdown() {
        assert_eq!(
            status().text(),
            "Krabb 0.2.0\n├─ Intelligence: openai / gpt\n└─ Conversation: idle, 2 messages\n\
             Send /help for commands."
        );

        assert_eq!(
            status().markdown(),
            "Krabb 0.2.0\n```\n├─ Intelligence: openai / gpt\n└─ Conversation: idle, 2 \
             messages\n```\nSend /help for commands."
        );
    }

    #[test]
    fn a_sentence_stays_a_sentence_everywhere() {
        let reply = Reply::from("Stopping the current reply.");

        assert_eq!(reply.text(), "Stopping the current reply.");
        assert_eq!(reply.markdown(), "Stopping the current reply.");

        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({"title": reply.text()})
        );
    }

    #[test]
    fn splits_between_whole_branches_and_keeps_the_title_and_note() {
        let mut reply = Reply::new("Commands").note("Ask in plain words too.");

        for index in 0..6 {
            reply = reply.branch(format!("/command{index}"), vec!["x".repeat(20)]);
        }

        let parts = reply.parts(120);

        assert!(parts.len() > 1, "{parts:?}");
        assert!(parts.iter().all(|part| part.markdown().chars().count() <= 120), "{parts:?}");
        assert!(parts.iter().all(|part| part.title.as_deref() == Some("Commands")));
        assert_eq!(parts.iter().map(|part| part.branches.len()).sum::<usize>(), 6);
        assert_eq!(parts.last().unwrap().note.as_deref(), Some("Ask in plain words too."));
        assert!(parts[..parts.len() - 1].iter().all(|part| part.note.is_none()));
        assert_eq!(reply.parts(10_000), vec![reply.clone()]);
    }

    #[test]
    fn values_cannot_close_the_code_block_or_fill_a_message() {
        let reply = Reply::new("Krabb")
            .branch("Intelligence: openai / ```@everyone", vec!["x".repeat(900)]);

        let markdown = reply.markdown();

        assert_eq!(markdown.matches("```").count(), 2, "{markdown}");
        assert!(markdown.contains("ˋˋˋ@everyone"), "{markdown}");
        assert!(markdown.lines().all(|line| line.chars().count() <= LINE + 1), "{markdown}");
        assert!(reply.text().contains("```@everyone"), "plain text keeps the value as it is");
    }

    #[test]
    fn values_with_line_breaks_stay_on_their_branch() {
        let reply = Reply::new("Memories:").branch("note", vec!["first\nsecond\r\nthird".into()]);

        assert_eq!(reply.text(), "Memories:\n└─ note\n   └─ first second third");
    }

    #[test]
    fn round_trips_as_structured_data() {
        let value = serde_json::to_value(status()).unwrap();

        assert_eq!(value["branches"][0]["label"], "Intelligence: openai / gpt");
        assert_eq!(serde_json::from_value::<Reply>(value).unwrap(), status());
    }
}
