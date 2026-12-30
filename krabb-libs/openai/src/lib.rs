//! OpenAI API integration shared by the OpenAI, Codex, and local providers.
#![forbid(unsafe_code)]

pub mod chat;
pub mod responses;

use krabb_core::context::{Profile, Window};

/// The context that the hosted search tool accepts, however long the one of the model is.
/// See <https://developers.openai.com/api/docs/guides/tools-web-search>.
const SEARCH_TOKENS: u64 = 128_000;

/// The Models API does not publish context limits; use documented model families
/// with an explicit override for deployments and models outside this catalog.
pub fn profile(model: &str, configured: &str) -> krabb_core::Result<Profile> {
    let tokens = match configured.trim() {
        "" | "auto" => capacity(model),
        value => value.parse::<u32>().ok().filter(|value| *value > 1).map(u64::from).ok_or_else(
            || {
                krabb_core::Error::Denied(
                    "Context length must be auto or a positive token count greater than one."
                        .into(),
                )
            },
        )?,
    };

    let search = search(model);

    let window = |tokens: u64| Window {
        tokens,
        output: krabb_core::limits::reply_tokens().min(tokens / 2).min(longest(model)),
    };

    let full = window(tokens);

    full.input()?;

    let limited = search && tokens > SEARCH_TOKENS;

    Ok(Profile {
        execution: None,
        window: Some(if limited { window(SEARCH_TOKENS) } else { full }),
        without_search: limited.then_some(full),
        compact: false,
        search,
    })
}

/// The longest reply that a model accepts to be asked for, where that is below the longest one that
/// a setting allows.
fn longest(model: &str) -> u64 {
    let starts = |name| model.starts_with(name);

    if starts("gpt-4o") || starts("chatgpt-4o") || is_chat(model) {
        16_384
    } else if starts("gpt-3.5") || starts("gpt-4-") || model == "gpt-4" {
        4_096
    } else {
        u64::MAX
    }
}

/// The models of ChatGPT, such as `gpt-5.1-chat-latest`, have a smaller context than their family.
fn is_chat(model: &str) -> bool {
    model.starts_with("gpt-5") && model.contains("-chat")
}

/// The context that a request may fill. GPT-5 and GPT-6 keep the space of their longest reply free,
/// so they accept less than the context on their page. See
/// <https://developers.openai.com/api/docs/models>.
fn capacity(model: &str) -> u64 {
    let starts = |name| model.starts_with(name);
    let is_small = model.contains("-mini") || model.contains("-nano");

    if is_chat(model) || starts("gpt-5-pro") {
        128_000
    } else if starts("gpt-6") || ((starts("gpt-5.4") || starts("gpt-5.5")) && !is_small) {
        922_000
    } else if starts("gpt-5") {
        272_000
    } else if model.starts_with("gpt-4.1") {
        1_047_576
    } else if model.starts_with("gpt-4o") {
        128_000
    } else if model.starts_with("o3") || model.starts_with("o4") {
        200_000
    } else {
        4096
    }
}

pub fn search(model: &str) -> bool {
    (model.starts_with("gpt-6")
        || model.starts_with("gpt-5")
        || model.starts_with("gpt-4.1")
        || model.starts_with("gpt-4o")
        || model == "o3"
        || model.starts_with("o4-mini"))
        && !model.starts_with("gpt-4.1-nano")
        && !["audio", "realtime", "search", "transcribe", "tts"]
            .iter()
            .any(|kind| model.contains(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_families_reserve_output_and_observe_the_search_limit() {
        for (model, capacity) in [
            ("gpt-6-luna", 922000),
            ("gpt-5.5", 922000),
            ("gpt-5.4-mini", 272000),
            ("gpt-5.1-chat-latest", 128000),
            ("gpt-5-pro", 128000),
            ("gpt-5", 272000),
            ("gpt-4.1", 1047576),
            ("gpt-4o", 128000),
            ("o3", 200000),
            ("o4-mini", 200000),
        ] {
            assert_eq!(super::capacity(model), capacity);
            let profile = profile(model, "auto").unwrap();

            assert!(profile.search);
            assert_eq!(profile.window, Some(Window { tokens: 128000, output: 4096 }));

            let full = (capacity > 128000).then_some(Window { tokens: capacity, output: 4096 });

            assert_eq!(profile.without_search, full);
        }

        assert!(!search("gpt-4.1-nano"));

        assert!(!search("custom"));
        assert_eq!((longest("gpt-4o-mini"), longest("gpt-5.1-chat-latest")), (16_384, 16_384));
        assert_eq!((longest("gpt-4-turbo"), longest("gpt-4.1")), (4_096, u64::MAX));
        assert_eq!(profile("custom", "").unwrap().window.unwrap().tokens, 4096);
        assert_eq!(profile("custom", "32768").unwrap().window.unwrap().tokens, 32768);

        // A length that somebody set counts in the same way.
        let raised = profile("gpt-6-luna", "300000").unwrap();
        let lowered = profile("gpt-6-luna", "64000").unwrap();

        assert_eq!(raised.window.unwrap().tokens, 128000);
        assert_eq!(raised.without_search.unwrap().tokens, 300000);
        assert_eq!((lowered.window.unwrap().tokens, lowered.without_search), (64000, None));

        for invalid in ["private-value", "0", "1", "-1", "4294967296"] {
            let error = profile("custom", invalid).unwrap_err().to_string();

            assert!(!error.contains("private-value"));
        }
    }
}
