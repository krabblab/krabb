use super::*;
use crate::server::{PAUSE_EXTENSION, START_EXTENSION, Server, serve};

use std::sync::{Arc, Mutex};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const TOKEN: &str = "partner-token";

/// A client granted only `read`.
const READER: &str = "reader-token";

/// A host that knows one client token and one agent, and remembers every task it started.
fn host(tasks: Arc<Mutex<Vec<String>>>) -> impl FnMut(&str, &Value) -> krabb_test::host::Answer {
    move |method, params| {
        if params["token"] != TOKEN && params["token"] != READER {
            return Err((-32001, "The remote client token is not valid.".into()));
        }

        if method != "host/remote.call" {
            return Err((-32601, "Unexpected.".into()));
        }

        let arguments = &params["arguments"];

        match params["operation"].as_str().unwrap_or_default() {
            "agent_send" | "task_cancel" if params["token"] == READER => {
                Err((-32005, "This client is not granted that operation.".into()))
            }

            "agent_send" if arguments["agent"] == "travel" => {
                let mut tasks = tasks.lock().unwrap();

                tasks.push(arguments["text"].as_str().unwrap().to_owned());

                Ok(json!({"task": format!("task-{}", tasks.len()), "status": "queued"}))
            }

            "agent_send" => Err((-32003, "This client may not reach that agent.".into())),

            "task_read" if arguments["task"] == "task-1" => Ok(json!({
                "task": "task-1", "state": "completed", "text": "Take the train.",
                "context": "holiday"
            })),

            "task_read" => Err((-32004, "Task not found.".into())),

            "task_pause" => Ok(json!({"task": arguments["task"], "state": "paused",
                "context": "holiday"})),

            "task_resume" => {
                Err((-32002, "The task cannot take that now: it is not paused.".into()))
            }

            "task_cancel" => Err((-32002, "The task has already ended.".into())),
            _ => Err((-32602, "This operation does not exist.".into())),
        }
    }
}

async fn server() -> (String, Arc<Mutex<Vec<String>>>) {
    let tasks = Arc::new(Mutex::new(Vec::new()));

    let emitter = krabb_test::host::emitter(crate::hello(), host(Arc::clone(&tasks))).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let base = Arc::from(format!("http://{address}"));

    tokio::spawn(serve(listener, Server { emitter, base }));

    (address, tasks)
}

/// One raw HTTP exchange: the status code and the JSON body.
async fn exchange(address: &str, request: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(address).await.unwrap();

    stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();

    stream.read_to_string(&mut response).await.unwrap();

    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = response.rsplit("\r\n\r\n").next().unwrap_or_default();

    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn post(address: &str, agent: &str, token: Option<&str>, body: &Value) -> (u16, Value) {
    let body = body.to_string();
    let authorization = token.map(|token| format!("Authorization: bearer {token}\r\n"));

    let request = format!(
        "POST /agents/{agent}?trace=1 HTTP/1.1\r\nHost: {address}\r\n{}Content-Length: {}\r\n\r\n{body}",
        authorization.unwrap_or_default(),
        body.len()
    );

    exchange(address, &request).await
}

fn send(immediately: bool) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": {
        "message": {"messageId": "m1", "contextId": "holiday", "parts": [{"text": "To Lyon?"}]},
        "configuration": {"returnImmediately": immediately}
    }})
}

#[tokio::test]
async fn the_server_answers_cards_calls_and_refusals_like_an_a2a_agent() {
    let (address, tasks) = server().await;

    let card = "GET /agents/travel/.well-known/agent-card.json HTTP/1.1\r\nHost: x\r\n\r\n";

    let (status, card) = exchange(&address, card).await;

    assert_eq!(status, 200);
    assert_eq!(card["supportedInterfaces"][0]["url"], format!("http://{address}/agents/travel"));

    let missing = "GET /elsewhere HTTP/1.1\r\nHost: x\r\n\r\n";

    assert_eq!(exchange(&address, missing).await.0, 404);
    assert_eq!(post(&address, "travel", None, &send(true)).await.0, 401);
    assert_eq!(post(&address, "travel", Some("guess"), &send(true)).await.0, 401);
    assert_eq!(post(&address, "private", Some(TOKEN), &send(true)).await.0, 403);
    assert_eq!(post(&address, "travel", Some(READER), &send(true)).await.0, 403);

    // A blocking message waits for the completed task, which names its context.
    let (status, reply) = post(&address, "travel", Some(TOKEN), &send(false)).await;
    let task = &reply["result"]["task"];

    assert_eq!(status, 200, "{reply}");
    assert_eq!(task["status"]["state"], "TASK_STATE_COMPLETED");
    assert_eq!(task["status"]["message"]["parts"][0]["text"], "Take the train.");
    assert_eq!(task["contextId"], "holiday");
    assert_eq!(*tasks.lock().unwrap(), ["To Lyon?"]);

    let call = |method: &str, id: &str| json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": {"id": id}});

    let (_, found) = post(&address, "travel", Some(TOKEN), &call("GetTask", "task-1")).await;

    assert_eq!(found["result"]["id"], "task-1");

    for (method, id, code) in [
        ("GetTask", "task-9", -32001),
        ("CancelTask", "task-1", -32002),
        ("ListTasks", "task-1", -32601),
        ("GetTask", "", -32602),
    ] {
        let (_, refused) = post(&address, "travel", Some(TOKEN), &call(method, id)).await;

        assert_eq!(refused["error"]["code"], code, "{method} {id}: {refused}");
    }

    let follow = json!({"jsonrpc": "2.0", "id": 3, "method": "SendMessage",
        "params": {"message": {"messageId": "m2", "taskId": "task-1", "parts": [{"text": "x"}]}}});

    let (_, follow) = post(&address, "travel", Some(TOKEN), &follow).await;

    assert_eq!(follow["error"]["code"], -32004);
}

#[tokio::test]
async fn unreadable_requests_are_refused_without_reaching_the_host() {
    let (address, tasks) = server().await;

    let invalid = format!(
        "POST /agents/travel HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: 3\r\n\r\nnot"
    );

    assert_eq!(exchange(&address, &invalid).await.1["error"]["code"], -32700);

    let chunked = format!(
        "POST /agents/travel HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\
         Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
    );

    assert_eq!(exchange(&address, &chunked).await.0, 411);

    let lengthless =
        format!("POST /agents/travel HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n");

    assert_eq!(exchange(&address, &lengthless).await.0, 411);

    // A client that asks before sending its body gets permission, then an answer.
    let body = send(true).to_string();
    let mut stream = TcpStream::connect(&address).await.unwrap();

    stream
        .write_all(
            format!(
                "POST /agents/travel HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\
                 Expect: 100-continue\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();

    let mut interim = [0_u8; 25];

    stream.read_exact(&mut interim).await.unwrap();

    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");

    stream.write_all(body.as_bytes()).await.unwrap();

    let mut response = String::new();

    stream.read_to_string(&mut response).await.unwrap();

    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(*tasks.lock().unwrap(), ["To Lyon?"]);
}

#[tokio::test]
async fn the_card_offers_pause_and_idempotent_start_and_the_server_honours_them() {
    let (address, _) = server().await;

    let card = "GET /agents/travel/.well-known/agent-card.json HTTP/1.1\r\nHost: x\r\n\r\n";
    let (_, card) = exchange(&address, card).await;

    let offered = card["capabilities"]["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|extension| extension["uri"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(offered, [PAUSE_EXTENSION, START_EXTENSION]);

    let call = |method: &str| json!({"jsonrpc": "2.0", "id": 4, "method": method, "params": {"id": "task-1"}});

    let (_, paused) = post(&address, "travel", Some(TOKEN), &call("PauseTask")).await;
    let paused = &paused["result"];

    assert_eq!(paused["status"]["state"], "TASK_STATE_WORKING", "{paused}");
    assert_eq!(paused["metadata"][PAUSE_EXTENSION]["paused"], true);

    let (_, refused) = post(&address, "travel", Some(TOKEN), &call("ResumeTask")).await;

    assert_eq!(refused["error"]["code"], -32002);
    assert!(refused["error"]["message"].as_str().unwrap().contains("not paused"), "{refused}");
}
