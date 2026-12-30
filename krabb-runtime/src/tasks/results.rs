//! Large results of earlier tools, which a step would otherwise send again with every call.

use super::*;

/// A result with more characters than this is large.
const LARGE: usize = 4 * 1024;
const EXCERPT: usize = 1024;

/// The characters that shortening has to save. Every change makes the provider read the
/// conversation again at its full price, so it happens rarely and for many results at once.
const WORTH: usize = 24 * 1024;

/// The replies whose results stay whole, because the model is still working with them.
const RECENT: usize = 2;

/// Shortens the large results in MESSAGES that are not RECENT, once that saves enough. The step's
/// journal keeps the full ones. Returns whether anything changed.
pub(crate) fn shorten(messages: &mut [Message]) -> bool {
    let recent = messages
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, message)| message.role == Role::Assistant)
        .nth(RECENT - 1)
        .map_or(0, |(index, _)| index);

    let mut large = Vec::new();
    let mut saved = 0;

    for (index, message) in messages[..recent].iter().enumerate() {
        if message.role != Role::Tool {
            continue;
        }

        let total = input::text(message).chars().count();

        if total > LARGE {
            large.push((index, total));
            saved += total - EXCERPT;
        }
    }

    if saved < WORTH {
        return false;
    }

    for (index, total) in large {
        let message = &mut messages[index];
        let excerpt = input::text(message).chars().take(EXCERPT).collect::<String>();

        let text = format!(
            "{excerpt}\n\n[Krabb shortened this earlier result: {EXCERPT} of {total} characters are \
             shown. Call `{}` with result `{}` and an offset to read the rest again.]",
            input::NAME,
            message.id
        );

        let others =
            message.content.iter().filter(|content| !matches!(content, Content::Text { .. }));

        message.content = std::iter::once(Content::Text { text }).chain(others.cloned()).collect();
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, id: &str, text: String) -> Message {
        Message {
            id: id.into(),
            session: "task-1".into(),
            role,
            sender: None,
            content: vec![Content::Text { text }],
        }
    }

    /// A step with one result for each of SIZES, each from its own reply.
    fn step(sizes: &[usize]) -> Vec<Message> {
        sizes
            .iter()
            .enumerate()
            .flat_map(|(index, size)| {
                [
                    message(Role::Assistant, &format!("assistant-{index}"), "Reading.".into()),
                    message(Role::Tool, &format!("tool-{index}"), "é".repeat(*size)),
                ]
            })
            .collect()
    }

    fn sizes(messages: &[Message]) -> Vec<usize> {
        messages
            .iter()
            .filter(|message| message.role == Role::Tool)
            .map(|message| input::text(message).chars().count())
            .collect()
    }

    #[test]
    fn older_large_results_are_shortened_and_say_how_to_read_them() {
        let mut messages = step(&[20_000, 100, 20_000, 20_000, 20_000]);

        assert!(shorten(&mut messages));

        let after = sizes(&messages);

        assert!(after[0] < 1_300 && after[2] < 1_300, "{after:?}");
        assert_eq!((after[1], after[3], after[4]), (100, 20_000, 20_000));

        let note = input::text(&messages[1]);

        assert!(note.contains("1024 of 20000 characters"), "{note}");
        assert!(note.contains("`task_read` with result `tool-0`"), "{note}");

        // What is short already stays as it is.

        assert!(!shorten(&mut messages));
        assert_eq!(sizes(&messages), after);
    }

    #[test]
    fn nothing_changes_while_it_would_save_little_or_all_of_it_is_recent() {
        for sizes in [&[20_000, 20, 20][..], &[4_096; 20], &[60_000, 60_000], &[]] {
            assert!(!shorten(&mut step(sizes)), "{sizes:?}");
        }
    }
}
