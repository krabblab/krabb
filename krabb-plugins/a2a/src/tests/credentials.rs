use super::*;

use krabb_core::{
    operation::{self, Query, Receipt, Start, State},
    types::Response,
};

fn task(state: &str) -> String {
    json!({"jsonrpc":"2.0","id":1,"result":{"id":"remote-task-1",
        "status":{"state":state,"message":{"parts":[{"text":"Saved report"}]}}}})
    .to_string()
}

fn grant(token: &str) -> String {
    json!({"access_token":token,"token_type":"Bearer","expires_in":3600}).to_string()
}

fn oauth(base: &str) -> A2aConfig {
    A2aConfig {
        card: Some(base.into()),
        token_url: Some(format!("{base}/token")),
        client_id: Some("krabb client".into()),
        client_secret: Some("s3cr&t".into()),
        scope: Some("tasks.write".into()),
        ..Default::default()
    }
}

async fn call(method: &str, params: Value, config: &A2aConfig) -> krabb_core::Result<Response> {
    let (output, _events) = tokio::sync::mpsc::channel(8);

    let mut emitter = krabb_core::plugin::Emitter::new(output);

    crate::operation::call(&client(), 1, method, params, &mut emitter, config).await
}

fn start() -> Value {
    serde_json::to_value(Start {
        id: "host-task-1-operation-1".into(),
        name: "delegate".into(),
        arguments: json!({"prompt":"Prepare the report"}),
    })
    .unwrap()
}

#[tokio::test]
async fn client_credentials_buy_a_bearer_token_that_only_the_agent_receives() {
    let metadata = card("MOCK_ENDPOINT", false);

    let (base, server) = mock_server(vec![
        ("application/json".into(), metadata.clone()),
        ("application/json".into(), grant("access-1")),
        ("application/json".into(), task("TASK_STATE_WORKING")),
        ("application/json".into(), metadata),
        ("application/json".into(), task("TASK_STATE_COMPLETED")),
    ])
    .await;

    let config = oauth(&base);
    let started = call(operation::START, start(), &config).await.unwrap();
    let started: Receipt = serde_json::from_value(started.result.unwrap()).unwrap();

    let query = Query { name: "delegate".into(), handle: started.handle.unwrap() };
    let inspected = call(operation::INSPECT, serde_json::to_value(query).unwrap(), &config).await;
    let inspected: Receipt = serde_json::from_value(inspected.unwrap().result.unwrap()).unwrap();

    assert_eq!(inspected.state, State::Completed);

    let requests: Vec<String> =
        server.await.unwrap().into_iter().map(|request| request.to_lowercase()).collect();

    // Discovery never carries a credential, and the secret goes only to the token URL.

    assert!(!requests[0].contains("authorization"));
    assert!(requests[1].starts_with("post /token"));

    assert!(
        requests[1].contains(&"authorization: basic a3JhYmIrY2xpZW50OnMzY3IlMjZ0".to_lowercase())
    );

    assert!(requests[1].ends_with("grant_type=client_credentials&scope=tasks.write"));

    // The token is kept, so the inspection reuses it without another grant.
    for request in [&requests[2], &requests[4]] {
        assert!(request.contains("authorization: bearer access-1"), "{request}");
    }

    assert_eq!(requests.iter().filter(|request| request.starts_with("post /token")).count(), 1);
}

#[tokio::test]
async fn a_rejected_token_is_dropped_and_the_next_request_asks_again() {
    let metadata = card("MOCK_ENDPOINT", false);

    let (base, server) = mock_server(vec![
        ("application/json".into(), metadata.clone()),
        ("application/json".into(), grant("expired")),
        ("401 application/json".into(), json!({"error":"invalid_token"}).to_string()),
        ("application/json".into(), metadata),
        ("application/json".into(), grant("fresh")),
        ("application/json".into(), task("TASK_STATE_WORKING")),
    ])
    .await;

    let config = oauth(&base);
    let error = call(operation::START, start(), &config).await.unwrap_err();

    assert!(error.to_string().contains("401 Unauthorized"));

    call(operation::START, start(), &config).await.unwrap();

    let requests: Vec<String> =
        server.await.unwrap().into_iter().map(|request| request.to_lowercase()).collect();

    // The rejected send was not replayed: the second one is the person's next request.

    assert_eq!(requests.iter().filter(|request| request.contains("sendmessage")).count(), 2);
    assert!(requests[5].contains("authorization: bearer fresh"));
}

#[test]
fn half_set_or_conflicting_credentials_are_refused_with_a_next_step() {
    let mut config =
        A2aConfig { token_url: Some("https://auth.example/token".into()), ..Default::default() };

    let partial = config.oauth().unwrap_err().to_string();

    assert!(partial.contains("KRABB_A2A_CLIENT_ID") && partial.contains("Set the missing ones"));

    config.client_id = Some("krabb".into());
    config.client_secret = Some("secret".into());
    config.token = Some("static".into());

    assert!(config.oauth().unwrap_err().to_string().contains("Keep only one of them"));

    config.token = None;

    assert!(config.oauth().unwrap().is_some());
    assert!(config.credentialed());
    assert!(!A2aConfig::default().credentialed());
}

#[tokio::test]
async fn a_refused_grant_names_the_error_code_but_never_the_secret() {
    let (base, server) = mock_server(vec![
        ("application/json".into(), card("MOCK_ENDPOINT", false)),
        ("401 application/json".into(), json!({"error":"invalid_client"}).to_string()),
    ])
    .await;

    let error = call(operation::START, start(), &oauth(&base)).await.unwrap_err().to_string();

    assert!(error.contains("invalid_client") && error.contains("Check the client ID"));
    assert!(!error.contains("s3cr"));

    server.await.unwrap();
}
