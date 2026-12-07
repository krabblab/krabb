use super::*;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "partner-token";

/// A host with one client that may reach one agent, whose tasks finish at once.
fn answers(method: &str, params: &Value) -> krabb_test::host::Answer {
    if params["token"] != TOKEN {
        return Err((-32001, "The remote client token is not valid.".into()));
    }

    if method == "host/remote.catalog" {
        return Ok(json!({"client": "partner", "operations": []}));
    }

    let arguments = &params["arguments"];

    match params["operation"].as_str().unwrap_or_default() {
        "agents_list" => Ok(json!({"client": "partner", "agents": ["research"]})),

        "agent_send" if arguments["agent"] != "research" => {
            Err((-32003, "This client may not reach that agent.".into()))
        }

        "agent_send" => Ok(json!({"task": "task-1", "status": "queued",
            "context": arguments["context"], "conversation": "remote-1",
            "echo": arguments["text"]})),

        "task_read" if arguments["task"] == "task-2" => Ok(json!({"task": "task-2",
            "state": "blocked", "text": null,
            "approval": {"id": "approval-1", "tool": "web_fetch", "text": "Fetch the forecast."}})),

        "task_read" => Ok(json!({"task": arguments["task"], "state": "completed",
            "text": "Sunny.", "approval": null})),

        "task_approve" => Ok(json!({"task": arguments["task"], "state": "running",
            "approval": null})),

        "task_pause" | "task_resume" => Ok(json!({"task": arguments["task"],
            "state": if params["operation"] == "task_pause" { "paused" } else { "queued" }})),

        "task_steer" => Ok(json!({"task": arguments["task"], "state": "pausing",
            "echo": arguments["instruction"]})),

        "command_run" => Ok(json!({"handled": true, "text": "Status", "reply":
            {"title": "Status", "agent": arguments["agent"], "command": arguments["text"],
            "context": arguments["context"]}})),

        _ => Err((-32602, "This operation does not exist.".into())),
    }
}

async fn server(rate: u32) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();

    let emitter = krabb_test::host::emitter(crate::hello(), answers).await;
    let context = Context::new(emitter, Duration::from_secs(5), rate);

    tokio::spawn(listen(listener, Arc::new(context)));

    address
}

/// Sends one request and returns the status and the raw body.
async fn exchange(
    address: &str,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
) -> (u16, String) {
    let mut stream = TcpStream::connect(address).await.unwrap();

    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );

    stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();

    stream.read_to_string(&mut response).await.unwrap();

    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = response.split_once("\r\n\r\n").map(|(_, body)| body.to_owned()).unwrap_or_default();

    (status, body)
}

fn bearer() -> String {
    format!("Authorization: Bearer {TOKEN}\r\n")
}

#[test]
fn the_server_listens_beyond_this_machine_only_when_asked() {
    let parsed = |args: &[&str]| options(args).map_err(|error| error.to_string());

    assert_eq!(
        parsed(&["serve"]).unwrap(),
        Options { listen: DEFAULT_LISTEN.into(), public: false }
    );

    let public = parsed(&["serve", "--public", "--listen", "0.0.0.0:8790"]).unwrap();

    assert_eq!(public, Options { listen: "0.0.0.0:8790".into(), public: true });
    assert!(address(&public).is_ok());

    let private = Options { listen: "0.0.0.0:8790".into(), public: false };

    assert!(address(&private).unwrap_err().to_string().contains("--public"));
    assert!(parsed(&["serve", "--listen"]).is_err());
    assert!(parsed(&["start"]).is_err());
}

#[test]
fn only_pages_on_this_machine_count_as_loopback_origins() {
    assert!(loopback("http://localhost:3000"));
    assert!(loopback("http://127.0.0.1:8080"));
    assert!(loopback("http://[::1]:8080"));

    assert!(!loopback("https://evil.example"));
    assert!(!loopback("http://192.168.1.4:3000"));
}

#[tokio::test]
async fn every_request_needs_a_valid_key_and_a_known_route() {
    let address = server(100).await;

    assert_eq!(exchange(&address, "GET", "/v1/models", "", "").await.0, 401);

    let guessed = "Authorization: Bearer guess\r\n";

    assert_eq!(exchange(&address, "GET", "/v1/models", guessed, "").await.0, 401);
    assert_eq!(exchange(&address, "GET", "/v1/nothing", &bearer(), "").await.0, 404);
    assert_eq!(exchange(&address, "POST", "/v1/models", &bearer(), "").await.0, 405);

    let foreign = format!("{}Origin: https://evil.example\r\n", bearer());

    assert_eq!(exchange(&address, "GET", "/v1/models", &foreign, "").await.0, 403);

    let (status, body) = exchange(&address, "GET", "/v1/models", &bearer(), "").await;
    let models: Value = serde_json::from_str(&body).unwrap();

    assert_eq!(status, 200);
    assert_eq!(models["data"][0]["id"], "research");
}

#[tokio::test]
async fn an_openai_client_gets_the_reply_with_any_model_name_when_it_has_one_agent() {
    let address = server(100).await;

    let request = json!({"model": "gpt-4o", "messages": [
        {"role": "user", "content": "Hello."},
        {"role": "assistant", "content": "Hi."},
        {"role": "user", "content": "Weather?"}
    ]});

    let (status, body) =
        exchange(&address, "POST", "/v1/chat/completions", &bearer(), &request.to_string()).await;

    let reply: Value = serde_json::from_str(&body).unwrap();

    assert_eq!(status, 200, "{body}");
    assert_eq!(reply["model"], "research");
    assert_eq!(reply["choices"][0]["message"]["content"], "Sunny.");

    let streamed = json!({"model": "research", "stream": true,
        "messages": [{"role": "user", "content": "Weather?"}]});

    let (status, body) =
        exchange(&address, "POST", "/v1/chat/completions", &bearer(), &streamed.to_string()).await;

    assert_eq!(status, 200);
    assert!(body.contains("\"role\":\"assistant\""), "{body}");
    assert!(body.contains("\"content\":\"Sunny.\""), "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");

    let empty = json!({"model": "research", "messages": [{"role": "system", "content": "x"}]});

    let (status, _) =
        exchange(&address, "POST", "/v1/chat/completions", &bearer(), &empty.to_string()).await;

    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_native_client_sends_messages_and_answers_approvals() {
    let address = server(100).await;
    let message = json!({"agent": "research", "text": "Plan the trip.", "context": "trip"});

    let (status, body) =
        exchange(&address, "POST", "/v1/messages", &bearer(), &message.to_string()).await;

    let read: Value = serde_json::from_str(&body).unwrap();

    assert_eq!(status, 200, "{body}");
    assert_eq!(read["text"], "Sunny.");

    let quick = json!({"agent": "research", "text": "Plan.", "wait": false});

    let (status, body) =
        exchange(&address, "POST", "/v1/messages", &bearer(), &quick.to_string()).await;

    assert_eq!(status, 202);
    assert!(body.contains("\"conversation\":\"remote-1\""), "{body}");

    let streamed = json!({"agent": "research", "text": "Plan.", "stream": true});

    let (_, body) =
        exchange(&address, "POST", "/v1/messages", &bearer(), &streamed.to_string()).await;

    assert!(body.starts_with("event: task\n"), "{body}");
    assert!(body.contains("event: message\ndata: {\"text\":\"Sunny.\"}"), "{body}");

    let stranger = json!({"agent": "writer", "text": "Plan."});

    let (status, _) =
        exchange(&address, "POST", "/v1/messages", &bearer(), &stranger.to_string()).await;

    assert_eq!(status, 403);

    let unnamed = exchange(&address, "POST", "/v1/tasks/task-2/approve", &bearer(), "").await;

    assert_eq!(unnamed.0, 400);

    let named = json!({"approval": "approval-1"}).to_string();

    let (status, body) =
        exchange(&address, "POST", "/v1/tasks/task-2/approve", &bearer(), &named).await;

    assert_eq!(status, 200);
    assert!(body.contains("\"state\":\"running\""), "{body}");
}

#[tokio::test]
async fn an_address_that_sends_too_much_waits_a_minute() {
    let address = server(2).await;

    assert_eq!(exchange(&address, "GET", "/v1/models", &bearer(), "").await.0, 200);
    assert_eq!(exchange(&address, "GET", "/v1/models", &bearer(), "").await.0, 200);
    assert_eq!(exchange(&address, "GET", "/v1/models", &bearer(), "").await.0, 429);
}

#[test]
fn settings_are_whole_numbers_within_their_limit() {
    assert_eq!(parse(RATE, None).unwrap(), 60);
    assert_eq!(parse(RATE, Some(" 120 ")).unwrap(), 120);

    for invalid in ["0", "10001", "fast", "-1"] {
        assert!(parse(RATE, Some(invalid)).unwrap_err().to_string().contains("KRABB_API_RATE"));
    }
}

#[tokio::test]
async fn serving_refuses_unknown_arguments_and_bad_addresses() {
    let mut emitter = krabb_test::host::emitter(crate::hello(), answers).await;

    for args in [json!(["start"]), json!(["serve", "--listen", "nowhere"])] {
        let refused = run(&json!({"name": "api", "args": args}), &mut emitter).await;

        assert!(refused.is_err(), "{args}");
    }
}

#[tokio::test]
async fn the_plugin_answers_only_its_own_command() {
    let hello = crate::hello();

    assert_eq!(hello.id, "api");
    assert_eq!(hello.commands[0].name, "api");

    let emitter = krabb_test::host::emitter(crate::hello(), answers).await;

    let other = krabb_core::types::Request::Call {
        jsonrpc: "2.0".into(),
        id: 1,
        method: "tools/list".into(),
        params: json!({}),
    };

    assert!(crate::call(other, emitter.clone()).await.unwrap().is_none());

    let wrong = krabb_core::types::Request::Call {
        jsonrpc: "2.0".into(),
        id: 2,
        method: "command".into(),
        params: json!({"name": "api", "args": ["start"]}),
    };

    assert!(crate::call(wrong, emitter).await.is_err());
}

/// Sends RAW as is and returns the status.
async fn raw(address: &str, raw: &str) -> u16 {
    let mut stream = TcpStream::connect(address).await.unwrap();

    stream.write_all(raw.as_bytes()).await.unwrap();

    let mut response = String::new();

    stream.read_to_string(&mut response).await.unwrap();

    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn malformed_requests_are_refused_with_the_reason() {
    let address = server(100).await;
    let head = format!("POST /v1/messages HTTP/1.1\r\nHost: x\r\n{}", bearer());

    assert_eq!(raw(&address, &format!("{head}Transfer-Encoding: chunked\r\n\r\n")).await, 411);
    assert_eq!(raw(&address, &format!("{head}Content-Length: ten\r\n\r\n")).await, 400);

    let twice = format!("{head}Content-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}");

    assert_eq!(raw(&address, &twice).await, 400);

    let huge = format!("{head}Content-Length: {}\r\n\r\n", 1024 * 1024);

    assert_eq!(raw(&address, &huge).await, 413);

    let padding = format!("X-Padding: {}\r\n", "x".repeat(20 * 1024));

    assert_eq!(raw(&address, &format!("{head}{padding}\r\n")).await, 431);

    let broken = format!("{head}Content-Length: 8\r\n\r\nnot json");

    assert_eq!(raw(&address, &broken).await, 400);

    let missing = json!({"agent": "research"}).to_string();

    assert_eq!(exchange(&address, "POST", "/v1/messages", &bearer(), &missing).await.0, 400);
}

#[tokio::test]
async fn the_other_native_routes_pass_through_to_krabb() {
    let address = server(100).await;

    for (method, path) in [
        ("GET", "/v1/agents"),
        ("GET", "/v1/tasks/task-1"),
        ("GET", "/v1/approvals"),
        ("GET", "/v1/conversations"),
        ("GET", "/v1/conversations/remote-1"),
        ("DELETE", "/v1/tasks/task-1"),
    ] {
        let (status, body) = exchange(&address, method, path, &bearer(), "").await;

        assert!([200, 400].contains(&status), "{method} {path}: {status} {body}");
    }

    let named = json!({"approval": "approval-1"}).to_string();

    let (status, _) = exchange(&address, "POST", "/v1/tasks/task-2/deny", &bearer(), &named).await;

    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_command_runs_as_command_run_and_answers_its_reply_as_data() {
    let address = server(100).await;
    let body = json!({"agent": "research", "text": "/status", "context": "trip"}).to_string();

    let (status, reply) = exchange(&address, "POST", "/v1/commands", &bearer(), &body).await;

    assert_eq!(status, 200, "{reply}");

    let reply: Value = serde_json::from_str(&reply).unwrap();

    assert_eq!(reply["reply"]["command"], "/status");
    assert_eq!(reply["reply"]["context"], "trip");

    let (status, _) = exchange(&address, "POST", "/v1/commands", &bearer(), "{}").await;

    assert_eq!(status, 400);
}

#[tokio::test]
async fn task_controls_pass_through_with_the_steering_instruction() {
    let address = server(100).await;

    let (status, paused) =
        exchange(&address, "POST", "/v1/tasks/task-1/pause", &bearer(), "").await;

    assert_eq!(status, 200, "{paused}");
    assert!(paused.contains("\"paused\""));

    let (status, resumed) =
        exchange(&address, "POST", "/v1/tasks/task-1/resume", &bearer(), "").await;

    assert_eq!(status, 200, "{resumed}");

    let body = json!({"instruction": "Only the first day."}).to_string();

    let (status, steered) =
        exchange(&address, "POST", "/v1/tasks/task-1/steer", &bearer(), &body).await;

    assert_eq!(status, 200, "{steered}");
    assert!(steered.contains("Only the first day."));

    let (status, _) = exchange(&address, "POST", "/v1/tasks/task-1/steer", &bearer(), "{}").await;

    assert_eq!(status, 400);
}
