//! The models of OpenRouter that Krabb can work with, the most popular first.
//! <https://openrouter.ai/docs/guides/overview/models>

use krabb_http::models::{Model, Page};
use serde_json::Value;

/// A page with every model could pass the limit of an answer.
const PAGE: usize = 200;

pub(super) async fn list(
    client: &reqwest::Client,
    key: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let limit = PAGE.to_string();

    // Krabb sends its tools with a message, and OpenRouter refuses those for a model without them.
    let request = |offset: Option<&str>| {
        client
            .get(format!("{base}/models"))
            .query(&[
                ("output_modalities", "text"),
                ("supported_parameters", "tools"),
                ("sort", "most-popular"),
                ("limit", &limit),
                ("offset", offset.unwrap_or("0")),
            ])
            .bearer_auth(key)
    };

    krabb_http::models::list("OpenRouter", request, page).await
}

fn page(body: &Value) -> Page {
    let models = body["data"].as_array().into_iter().flatten().filter_map(|model| {
        let name = model["name"].as_str().map(str::to_owned);

        Some(Model { id: model["id"].as_str()?.into(), name })
    });

    Page { models: models.collect(), next: body["links"]["next"].as_str().and_then(offset) }
}

/// Where the page at LINK starts. Only that is taken from it, so the key goes nowhere else.
fn offset(link: &str) -> Option<String> {
    let (_, query) = link.split_once('?')?;
    let value = query.split('&').find_map(|pair| pair.strip_prefix("offset="))?;

    value.parse::<usize>().ok().map(|offset| offset.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[tokio::test]
    async fn the_next_page_is_asked_from_the_same_server() {
        let first = json!({"data":[{"id":"maker/one", "name":"Maker: One"}],
            "links":{"next":"https://elsewhere.invalid/models?limit=200&offset=200"}});
        let second = json!({"data":[{"id":"maker/two"}], "links":{"next":null}});

        let (base, server) =
            krabb_test::http::responses(vec![(200, first.to_string()), (200, second.to_string())])
                .await;

        let listed = list(&reqwest::Client::new(), "fixture", &base).await.unwrap();

        assert_eq!(
            listed["text"],
            "OpenRouter models (2):\n  maker/one - Maker: One\n  maker/two - maker/two"
        );

        let requests = server.await.unwrap();

        assert!(requests[0].headers.contains("supported_parameters=tools"));
        assert!(requests[0].headers.contains("sort=most-popular"));
        assert!(requests[0].headers.contains("&offset=0 "));
        assert!(requests[1].headers.contains("&offset=200 "));
    }

    #[test]
    fn a_link_without_a_number_ends_the_list() {
        for link in ["https://example.com/models", "/models?offset=", "/models?offset=x&limit=1"] {
            assert_eq!(offset(link), None, "{link}");
        }

        assert_eq!(offset("/models?offset=400&limit=200").as_deref(), Some("400"));
    }
}
