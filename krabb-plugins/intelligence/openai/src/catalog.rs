//! The models that an OpenAI key can use, in the order it gives them.
//! <https://developers.openai.com/api/reference/resources/models/methods/list>

use krabb_http::models::{Model, Page, converses};
use serde_json::Value;

pub(super) async fn list(
    client: &reqwest::Client,
    key: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    // Another server names its models as it likes, so only OpenAI's own names say what they do.
    let url = reqwest::Url::parse(base).ok();
    let host = url.as_ref().and_then(reqwest::Url::host_str).unwrap_or_default();
    let is_openai = host == "api.openai.com" || host.ends_with(".api.openai.com");

    let request = |after: Option<&str>| {
        let after = after.map(|id| ("after", id));

        client.get(format!("{base}/models")).query(after.as_slice()).bearer_auth(key)
    };

    krabb_http::models::list("OpenAI", request, |body| page(body, is_openai)).await
}

fn page(body: &Value, is_openai: bool) -> Page {
    let models = body["data"].as_array().into_iter().flatten().filter_map(|model| {
        let id = model["id"].as_str().filter(|id| !is_openai || converses(id))?;

        Some(Model { id: id.into(), name: None })
    });

    let next = body["last_id"].as_str().filter(|_| body["has_more"] == true);

    Page { models: models.collect(), next: next.map(str::to_owned) }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[tokio::test]
    async fn every_model_of_another_server_is_listed() {
        let body = json!({"object":"list", "data":[{"id":"gpt-one"}, {"id":"my-image-model"}]});
        let (base, server) = krabb_test::http::responses(vec![(200, body.to_string())]).await;
        let listed = list(&reqwest::Client::new(), "fixture", &base).await.unwrap();

        assert_eq!(
            listed["text"],
            "OpenAI models (2):\n  gpt-one - gpt-one\n  my-image-model - my-image-model"
        );

        let requests = server.await.unwrap();

        assert!(requests[0].headers.starts_with("GET /models "));
        assert!(requests[0].headers.contains("authorization: Bearer fixture"));
    }

    #[test]
    fn models_of_openai_for_other_work_are_left_out() {
        let body = json!({"has_more":true, "last_id":"tts-1", "data":[
            {"id":"gpt-one"}, {"id":"tts-1"}, {"object":"model"}]});
        let Page { models, next } = page(&body, true);

        assert_eq!(models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["gpt-one"]);
        assert_eq!(next.as_deref(), Some("tts-1"));
    }
}
