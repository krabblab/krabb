//! Narrows the model list that a provider prints, for a chat and the terminal client.

const PART_LIMIT: usize = 100;

/// The models in TEXT whose id or name holds PART, as whole lines within LIMIT bytes, and how to see
/// the others. TEXT stays as it is when it lists no models, or when all of it is asked for and fits.
pub fn narrowed(text: &str, part: &str, limit: usize) -> String {
    // The part comes back in the answer, so it cannot start a line of its own there.
    let part = part.trim().to_lowercase();

    let part =
        part.chars().filter(|letter| crate::is_shown(*letter)).take(PART_LIMIT).collect::<String>();

    let is_model = |line: &&str| line.starts_with("  ") && line.contains(" - ");
    let models = text.lines().filter(is_model).collect::<Vec<_>>();

    if models.is_empty() || part.is_empty() && text.len() <= limit {
        let end = text.char_indices().map(|(at, letter)| at + letter.len_utf8());

        return text[..end.take_while(|end| *end <= limit).last().unwrap_or(0)].to_owned();
    }

    // A provider says below its models that there are more than it lists.
    let last = text.lines().next_back().filter(|line| !is_model(line));
    let more = last.map(|line| format!("\n{line}")).unwrap_or_default();

    let found = models.into_iter().filter(|line| line.to_lowercase().contains(&part));
    let found = found.collect::<Vec<_>>();

    if found.is_empty() {
        return format!(
            "No model has {part} in its name.\nSend /model list to see the options.{more}"
        );
    }

    let mut size = 0;

    let shown = found.iter().take_while(|line| {
        size += line.len() + 1;
        size <= limit
    });

    let shown = shown.copied().collect::<Vec<_>>();
    let lines = shown.join("\n");

    let with = if part.is_empty() { String::new() } else { format!(" with {part} in their name") };

    if shown.len() < found.len() {
        return format!(
            "Showing {} of {} models{with}:\n{lines}\nSend /model list <part> to find others by a part of \
             their name.{more}",
            shown.len(),
            found.len()
        );
    }

    format!("Models{with} ({}):\n{lines}{more}", found.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "Maker models (3):\n  a-one - Alpha One\n  a-two - Alpha Two\n  b-one - Beta One";

    #[test]
    fn a_part_of_a_name_finds_models() {
        assert_eq!(narrowed(TEXT, " ", 200), TEXT);

        assert_eq!(
            narrowed(TEXT, "ALPHA", 200),
            "Models with alpha in their name (2):\n  a-one - Alpha One\n  a-two - Alpha Two"
        );

        assert_eq!(
            narrowed(TEXT, "gam\n\u{202e}ma", 200),
            "No model has gamma in its name.\nSend /model list to see the options."
        );
    }

    #[test]
    fn a_long_list_ends_with_a_whole_line() {
        assert_eq!(
            narrowed(TEXT, "", 45),
            "Showing 2 of 3 models:\n  a-one - Alpha One\n  a-two - Alpha Two\n\
             Send /model list <part> to find others by a part of their name."
        );

        // The lines fit, and only the heading of the provider does not.

        assert!(narrowed(TEXT, "", 60).starts_with("Models (3):\n  a-one"));
    }

    #[test]
    fn a_list_that_goes_on_says_so_after_a_search() {
        let text = format!("{TEXT}\nOnly the start is shown.");

        for part in ["beta", "gamma"] {
            assert!(narrowed(&text, part, 200).ends_with("\nOnly the start is shown."), "{part}");
        }
    }

    #[test]
    fn a_text_without_models_stays() {
        let empty = "No Codex models are available for this account.";

        for part in ["", "gpt"] {
            assert_eq!(narrowed(empty, part, 200), empty);
        }

        assert_eq!(narrowed("éé", "", 3), "é");
    }
}
