//! The models that a Gemini key can use.
//! <https://ai.google.dev/api/models>

use krabb_http::models::{Model, Page, converses};
use serde_json::Value;

pub(super) async fn list(
    client: &reqwest::Client,
    key: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let request = |token: Option<&str>| {
        let token = token.map(|token| ("pageToken", token));

        client
            .get(format!("{base}/models"))
            .query(&[("pageSize", "1000")])
            .query(token.as_slice())
            .header("x-goog-api-key", key)
    };

    krabb_http::models::list("Gemini", request, page).await
}

fn page(body: &Value) -> Page {
    let models = body["models"].as_array().into_iter().flatten().filter_map(|model| {
        let id = model["name"].as_str()?;
        let id = id.strip_prefix("models/").unwrap_or(id);

        let methods = model["supportedGenerationMethods"].as_array()?;
        let is_fit = methods.iter().any(|method| method == "generateContent") && converses(id);

        is_fit.then(|| Model {
            id: id.into(),
            name: model["displayName"].as_str().map(str::to_owned),
        })
    });

    let next = body["nextPageToken"].as_str().filter(|token| !token.is_empty());

    Page { models: models.collect(), next: next.map(str::to_owned) }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[tokio::test]
    async fn only_models_that_hold_a_conversation_are_listed() {
        let first = json!({"nextPageToken":"more", "models":[
            {"name":"models/gemini-one", "displayName":"Gemini One",
                "supportedGenerationMethods":["generateContent", "countTokens"]},
            {"name":"models/gemini-one-tts", "supportedGenerationMethods":["generateContent"]},
            {"name":"models/embedder", "supportedGenerationMethods":["embedContent"]}]});
        let second = json!({"models":[
            {"name":"models/gemini-two", "supportedGenerationMethods":["generateContent"]}]});

        let (base, server) =
            krabb_test::http::responses(vec![(200, first.to_string()), (200, second.to_string())])
                .await;

        let listed = list(&reqwest::Client::new(), "fixture", &base).await.unwrap();

        assert_eq!(
            listed["text"],
            "Gemini models (2):\n  gemini-one - Gemini One\n  gemini-two - gemini-two"
        );

        let requests = server.await.unwrap();

        assert!(requests[0].headers.starts_with("GET /models?pageSize=1000 "));
        assert!(requests[0].headers.contains("x-goog-api-key: fixture"));
        assert!(requests[1].headers.starts_with("GET /models?pageSize=1000&pageToken=more "));
    }
}
