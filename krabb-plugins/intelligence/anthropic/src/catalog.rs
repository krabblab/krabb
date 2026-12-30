//! The models that an Anthropic key can use, in the order it gives them.
//! <https://platform.claude.com/docs/en/api/models/list>

use krabb_http::models::{Model, Page};
use serde_json::Value;

pub(super) async fn list(
    client: &reqwest::Client,
    key: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let base = super::validate_base(base)?;

    let request = |after: Option<&str>| {
        let after = after.map(|id| ("after_id", id));

        client
            .get(format!("{base}/v1/models"))
            .query(&[("limit", "1000")])
            .query(after.as_slice())
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
    };

    krabb_http::models::list("Anthropic", request, page).await
}

fn page(body: &Value) -> Page {
    let models = body["data"].as_array().into_iter().flatten().filter_map(|model| {
        let id = model["id"].as_str()?;
        let name = model["display_name"].as_str().unwrap_or(id);
        let ends = if model["lifecycle"] == "deprecated" { " (deprecated)" } else { "" };

        Some(Model { id: id.into(), name: Some(format!("{name}{ends}")) })
    });

    let next = body["last_id"].as_str().filter(|_| body["has_more"] == true);

    Page { models: models.collect(), next: next.map(str::to_owned) }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[tokio::test]
    async fn the_models_of_each_page_are_listed_with_their_names() {
        let first = json!({"has_more":true, "last_id":"claude-one", "data":[
            {"id":"claude-one", "display_name":"Claude One", "lifecycle":"active"}]});
        let second = json!({"has_more":false, "last_id":"claude-old", "data":[
            {"id":"claude-old", "display_name":"Claude Old", "lifecycle":"deprecated"}]});

        let (base, server) =
            krabb_test::http::responses(vec![(200, first.to_string()), (200, second.to_string())])
                .await;

        let listed = list(&reqwest::Client::new(), "fixture", &base).await.unwrap();

        assert_eq!(
            listed["text"],
            "Anthropic models (2):\n  claude-one - Claude One\n  claude-old - Claude Old (deprecated)"
        );

        let requests = server.await.unwrap();

        assert!(requests[0].headers.starts_with("GET /v1/models?limit=1000 "));
        assert!(requests[0].headers.contains("x-api-key: fixture"));
        assert!(requests[1].headers.starts_with("GET /v1/models?limit=1000&after_id=claude-one "));
    }
}
