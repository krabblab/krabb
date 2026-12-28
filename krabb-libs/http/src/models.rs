//! The model lists of providers with an API key, in the form that setup, `/model`, and clients read.

use krabb_core::types::CommandSpec;
use krabb_core::{Error, Result};
use serde_json::{Value, json};
use std::time::Duration;

/// How many pages of a list are read. Each provider here gives at least 200 models with a page.
const PAGES: usize = 10;

/// How many models are kept, so the answer to the host stays far below the limit of a message.
const MODELS: usize = 2000;

/// Setup and clients wait 30 seconds for a list, so one slow page still leaves time to say why.
const PAGE_TIME: Duration = Duration::from_secs(10);

const TOTAL_TIME: Duration = Duration::from_secs(25);

const BODY_LIMIT: usize = krabb_core::jsonl::MAX / 2;

const ID_LIMIT: usize = 256;

const NAME_LIMIT: usize = 80;

/// A model that can hold a conversation.
pub struct Model {
    pub id: String,
    pub name: Option<String>,
}

/// One page of a list, and what to ask with for the next one.
pub struct Page {
    pub models: Vec<Model>,
    pub next: Option<String>,
}

/// The command with which the plugin ID lists its models, for its `hello`.
pub fn command(id: &str, provider: &str) -> CommandSpec {
    CommandSpec {
        name: id.into(),
        description: format!("List the {provider} models your key can use."),
        interactive: false,
    }
}

/// Refuses each call of the command that ID adds but `models`.
pub fn asked(params: &Value, id: &str, provider: &str) -> Result<()> {
    if params["args"] == json!(["models"]) {
        return Ok(());
    }

    Err(Error::Denied(format!(
        "Unknown {provider} command.\nList the models with `krabb {id} models`."
    )))
}

/// Reads each page of PROVIDER's list. REQUEST makes the request for a page, from where the last one
/// ended, and PAGE reads its answer.
pub async fn list(
    provider: &str,
    request: impl Fn(Option<&str>) -> reqwest::RequestBuilder,
    page: impl Fn(&Value) -> Page,
) -> Result<Value> {
    let read = read_pages(provider, request, page);

    let (models, is_cut) = tokio::time::timeout(TOTAL_TIME, read).await.map_err(|_| {
        krabb_core::failure::transport(krabb_core::failure::Transport::TimedOut, provider)
    })??;

    Ok(json!({"text": text(provider, &models, is_cut)}))
}

async fn read_pages(
    provider: &str,
    request: impl Fn(Option<&str>) -> reqwest::RequestBuilder,
    page: impl Fn(&Value) -> Page,
) -> Result<(Vec<Model>, bool)> {
    let mut models: Vec<Model> = Vec::new();
    let mut known = std::collections::HashSet::new();
    let mut from: Option<String> = None;

    for _ in 0..PAGES {
        let body = body(provider, request(from.as_deref()).timeout(PAGE_TIME)).await?;
        let Page { models: found, next } = page(&body);

        let new = found.into_iter().filter(|model| is_id(&model.id));

        models.extend(new.filter(|model| known.insert(model.id.clone())));

        if models.len() > MODELS {
            models.truncate(MODELS);

            return Ok((models, true));
        }

        // A server that ignores where to start gives the same page for ever.
        if next.is_none() || next == from {
            return Ok((models, false));
        }

        from = next;
    }

    Ok((models, true))
}

async fn body(provider: &str, request: reqwest::RequestBuilder) -> Result<Value> {
    let mut response = request.send().await.map_err(|error| crate::transport(&error, provider))?;

    if !response.status().is_success() {
        return Err(crate::rejected(response, provider).await);
    }

    let mut bytes = Vec::new();

    while let Some(chunk) =
        response.chunk().await.map_err(|error| crate::transport(&error, provider))?
    {
        if chunk.len() > BODY_LIMIT.saturating_sub(bytes.len()) {
            return Err(Error::Denied(format!("The {provider} model list is too long.")));
        }

        bytes.extend_from_slice(&chunk);
    }

    serde_json::from_slice(&bytes)
        .map_err(|_| Error::Denied(format!("{provider} returned an invalid model list.")))
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= ID_LIMIT && id.chars().all(|letter| letter.is_ascii_graphic())
}

/// Whether LETTER shows as itself, and does not hide or turn around the text next to it.
fn is_shown(letter: char) -> bool {
    let is_mark = matches!(
        letter,
        '\u{ad}' | '\u{61c}' | '\u{feff}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
    );

    !is_mark && !letter.is_control()
}

/// What the name of a model says that does something else than hold a conversation. OpenAI and Gemini
/// give no field for it.
const OTHER_WORK: [&str; 13] = [
    "audio",
    "babbage",
    "dall",
    "davinci",
    "embedding",
    "image",
    "instruct",
    "moderation",
    "realtime",
    "sora",
    "transcribe",
    "tts",
    "whisper",
];

/// Whether the model ID of OpenAI or Gemini can hold a conversation, by its name.
pub fn converses(id: &str) -> bool {
    // People name their own tuned models, and those are for conversations.
    id.starts_with("ft:") || !id.split('-').any(|part| OTHER_WORK.contains(&part))
}

/// The lines `id - name`, which the host reads the ids from.
fn text(provider: &str, models: &[Model], is_cut: bool) -> String {
    if models.is_empty() {
        return format!("{provider} lists no models for your key.");
    }

    let lines = models.iter().map(|Model { id, name }| {
        let name = name.as_deref().unwrap_or(id);
        let name =
            name.chars().filter(|letter| is_shown(*letter)).take(NAME_LIMIT).collect::<String>();

        format!("  {id} - {name}")
    });

    let lines = lines.collect::<Vec<_>>().join("\n");
    let more = if is_cut { "\nThe list goes on, and only its start is shown." } else { "" };

    format!("{provider} models ({}):\n{lines}{more}", models.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(body: &Value) -> Page {
        let models = body["data"].as_array().into_iter().flatten().filter_map(|model| {
            let name = model["name"].as_str().map(str::to_owned);

            Some(Model { id: model["id"].as_str()?.into(), name })
        });

        Page { models: models.collect(), next: body["next"].as_str().map(str::to_owned) }
    }

    async fn read(replies: Vec<(u16, Value)>) -> (Result<Value>, Vec<String>) {
        let replies = replies.into_iter().map(|(status, body)| (status, body.to_string()));
        let (base, server) = krabb_test::http::responses(replies.collect()).await;
        let client = reqwest::Client::new();

        let request = |from: Option<&str>| {
            client.get(format!("{base}/models")).query(&[("from", from.unwrap_or("start"))])
        };

        let result = list("Fixture", request, page).await;
        let requests = server.await.unwrap().into_iter();

        (result, requests.map(|request| request.headers.lines().next().unwrap().into()).collect())
    }

    #[tokio::test]
    async fn every_page_is_read_and_each_model_shown_once() {
        let (listed, requests) = read(vec![
            (200, json!({"data":[{"id":"a","name":"Model A"}, {"id":"b"}], "next":"b"})),
            (200, json!({"data":[{"id":"b"}, {"id":"c","name":"C\u{1b}[31m\u{202e}"}]})),
        ])
        .await;

        let text = "Fixture models (3):\n  a - Model A\n  b - b\n  c - C[31m";

        assert_eq!(listed.unwrap()["text"], text);
        assert_eq!(requests, ["GET /models?from=start HTTP/1.1", "GET /models?from=b HTTP/1.1"]);
    }

    #[tokio::test]
    async fn a_list_that_repeats_itself_or_goes_on_ends() {
        let same = (200, json!({"data":[{"id":"a"}], "next":"a"}));
        let (listed, requests) = read(vec![same.clone(), same]).await;

        assert_eq!(listed.unwrap()["text"], "Fixture models (1):\n  a - a");
        assert_eq!(requests.len(), 2);

        let endless =
            (0..PAGES).map(|n| (200, json!({"data":[{"id":n.to_string()}], "next":n.to_string()})));

        let (listed, requests) = read(endless.collect()).await;
        let listed = listed.unwrap();

        assert!(listed["text"].as_str().unwrap().ends_with("only its start is shown."));
        assert_eq!(requests.len(), PAGES);
    }

    #[tokio::test]
    async fn a_page_with_too_many_models_is_cut() {
        let data = (0..=MODELS).map(|n| json!({"id":format!("model-{n}")})).collect::<Vec<_>>();
        let (listed, _) = read(vec![(200, json!({"data":data}))]).await;
        let listed = listed.unwrap();
        let text = listed["text"].as_str().unwrap();

        assert!(text.starts_with("Fixture models (2000):"));
        assert!(text.ends_with("only its start is shown."));
    }

    #[tokio::test]
    async fn names_that_cannot_be_chosen_are_left_out() {
        let long = "x".repeat(ID_LIMIT + 1);
        let data = json!({"data":[{"id":""}, {"id":"two words"}, {"id":"a\nb"}, {"id":"a\u{202e}b"}, {"id":long}]});
        let (listed, _) = read(vec![(200, data)]).await;

        assert_eq!(listed.unwrap()["text"], "Fixture lists no models for your key.");
    }

    #[tokio::test]
    async fn a_refusal_and_an_answer_that_is_no_list_are_errors() {
        for (status, body) in [(401, json!({"error":{"message":"bad key"}})), (200, json!("no"))] {
            let (listed, _) = read(vec![(status, body)]).await;

            assert_eq!(listed.is_err(), status == 401);
        }

        let (base, _server) = krabb_test::http::responses(vec![(200, "<html>".into())]).await;
        let request = |_: Option<&str>| reqwest::Client::new().get(&base);
        let error = list("Fixture", request, page).await.unwrap_err().to_string();

        assert!(error.contains("Fixture returned an invalid model list."), "{error}");
    }

    #[test]
    fn models_for_other_work_are_known_by_name() {
        for id in ["gpt-6-luna", "gemini-3.5-flash-lite", "o5", "ft:gpt-6-luna:me:my-image-bot:1"] {
            assert!(converses(id), "{id}");
        }

        for id in ["text-embedding-3-small", "gpt-image-2", "dall-e-3", "tts-1", "gpt-realtime"] {
            assert!(!converses(id), "{id}");
        }
    }

    #[test]
    fn only_the_models_command_is_known() {
        assert!(asked(&json!({"args":["models"]}), "fixture", "Fixture").is_ok());

        for args in [json!([]), json!(["model"]), json!(["models", "more"]), Value::Null] {
            let error = asked(&json!({"args":args}), "fixture", "Fixture").unwrap_err();

            assert!(error.to_string().contains("krabb fixture models"));
        }
    }
}
