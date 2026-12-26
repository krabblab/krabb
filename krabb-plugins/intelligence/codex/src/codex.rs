use std::{collections::BTreeSet, ffi::OsString, path::PathBuf, process::Stdio, time::Duration};

use krabb_core::{
    jsonl,
    plugin::Emitter,
    types::{Content, ContextUsage, Message, ModelReply, ModelRequest, Response, Role, ToolSpec},
};

use serde_json::{Value, json};

use tokio::{
    io::BufReader,
    process::{Child, ChildStdin, ChildStdout, Command},
    time::{Instant, MissedTickBehavior, timeout, timeout_at},
};

mod output;
mod process;
mod prompt;
mod server;

use output::*;
use process::*;
use prompt::*;
use server::*;

const BODY: usize = jsonl::MAX / 2;
const TOOL_CALLS: usize = 16;
const STREAM_EVENTS: usize = 200;
const TURN_EVENTS: usize = 4096;

// App-server startup and control requests may take up to one minute.
const RPC_TIMEOUT: Duration = Duration::from_secs(60);
const TURN_TIMEOUT: Duration = Duration::from_secs(115);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(890);

const COMMAND_HELP: &str = "Manage Codex sign-in and models.\n\nUsage: krabb codex <COMMAND>\n\nCommands:\n  login [--device]  Sign in to your Codex account.\n  status            Show whether Codex is signed in.\n  logout            Sign out of Codex.\n  models            List models available to this Codex account.\n  help              Show this help.\n\nRun `krabb codex <command> --help` for command-specific help.";

/// Confirms the Codex executable starts and has a signed-in account, without a model turn.
pub async fn check() -> krabb_core::Result<()> {
    check_with(binary(), codex_home()).await
}

async fn check_with(binary: OsString, home: Option<PathBuf>) -> krabb_core::Result<()> {
    let mut server = Server::start_with(binary, home).await?;

    server.initialize().await?;

    let result = server.call("account/read", json!({})).await?;

    if result["account"].is_null() {
        return Err(denied("Codex is not signed in.\nSign in with `krabb codex login`."));
    }

    Ok(())
}

pub async fn command(params: &Value, mut emitter: Emitter) -> krabb_core::Result<String> {
    command_with(params, &mut emitter, binary(), codex_home()).await
}

async fn command_with(
    params: &Value,
    emitter: &mut Emitter,
    binary: OsString,
    home: Option<PathBuf>,
) -> krabb_core::Result<String> {
    let name = params["name"].as_str().unwrap_or_default();
    let args = params["args"].as_array().cloned().unwrap_or_default();

    if name != "codex" {
        return Err(denied("Unknown Codex command."));
    }

    let command = args.first().and_then(Value::as_str).unwrap_or_default();

    if command.is_empty() || matches!(command, "help" | "--help" | "-h") {
        return Ok(COMMAND_HELP.into());
    }

    if args.iter().skip(1).filter_map(Value::as_str).any(|value| matches!(value, "--help" | "-h")) {
        return Ok(subcommand_help(command));
    }

    let valid = match command {
        "login" => args.len() == 1 || (args.len() == 2 && args[1] == "--device"),
        "status" | "logout" => args.len() == 1,
        "models" => args.len() == 1,
        _ => false,
    };

    if !valid {
        return Err(denied(&format!("Invalid Codex command.\n\n{COMMAND_HELP}")));
    }

    let mut server = Server::start_with(binary, home).await?;

    server.initialize().await?;

    match command {
        "login" => {
            login(&mut server, args.get(1).is_some_and(|value| value == "--device"), emitter).await
        }

        "status" if args.len() == 1 => {
            let result = server.call("account/read", json!({})).await?;

            if result["account"].is_null() {
                Ok("Codex is not signed in.".into())
            } else {
                Ok("Codex is signed in.".into())
            }
        }

        "logout" if args.len() == 1 => {
            server.call("account/logout", json!({})).await?;
            Ok("Codex signed out.".into())
        }

        "models" => models_list(&mut server).await,

        _ => Err(denied("Invalid Codex command.")),
    }
}

fn subcommand_help(command: &str) -> String {
    match command {
        "login" => "Sign in to your Codex account.\n\nUsage: krabb codex login [--device]\n\nOptions:\n  --device  Use device-code sign-in for a headless host.\n  -h, --help  Show this help.".into(),
        "status" => "Show whether Codex is signed in.\n\nUsage: krabb codex status\n\nOptions:\n  -h, --help  Show this help.".into(),
        "logout" => "Sign out of Codex.\n\nUsage: krabb codex logout\n\nOptions:\n  -h, --help  Show this help.".into(),
        "models" => "List models available to this Codex account.\n\nUsage: krabb codex models\n\nOptions:\n  -h, --help  Show this help.".into(),
        _ => format!("Unknown Codex command: {command}.\n\n{COMMAND_HELP}"),
    }
}

async fn models_list(server: &mut Server) -> krabb_core::Result<String> {
    let mut cursor = None;
    let mut models = Vec::new();

    for _ in 0..10 {
        let mut params = json!({"limit": 100, "includeHidden": false});

        if let Some(cursor) = cursor.take() {
            params["cursor"] = json!(cursor);
        }

        let page = server.call("model/list", params).await?;

        if let Some(items) = page["data"].as_array() {
            models.extend(items.iter().filter_map(|item| {
                let id = item["id"].as_str()?;
                let display = item["displayName"].as_str().unwrap_or(id);
                let default = item["isDefault"] == true;

                Some(if default {
                    format!("  {id} - {display} (default)")
                } else {
                    format!("  {id} - {display}")
                })
            }));
        }

        cursor = page["nextCursor"].as_str().map(str::to_owned);

        if cursor.is_none() {
            break;
        }
    }

    if models.is_empty() {
        return Ok("No Codex models are available for this account.".into());
    }

    let mut output = format!("Codex models ({}):\n{}", models.len(), models.join("\n"));

    if cursor.is_some() {
        output.push_str("\nOnly the first 1000 models are shown.");
    }

    Ok(output)
}

async fn login(
    server: &mut Server,
    device: bool,
    emitter: &mut Emitter,
) -> krabb_core::Result<String> {
    let kind = if device { "chatgptDeviceCode" } else { "chatgpt" };

    let result = server.call("account/login/start", json!({"type": kind})).await?;

    let login_id = result["loginId"]
        .as_str()
        .ok_or_else(|| denied("Codex did not return a login identifier."))?;

    let instructions = if device {
        let url = result["verificationUrl"]
            .as_str()
            .ok_or_else(|| denied("Codex did not return a device verification URL."))?;
        let code = result["userCode"]
            .as_str()
            .ok_or_else(|| denied("Codex did not return a device code."))?;
        format!("Open {url} and enter this one-time code: {code}\n")
    } else {
        let url = result["authUrl"]
            .as_str()
            .ok_or_else(|| denied("Codex did not return a sign-in URL."))?;
        format!("Open this URL to sign in to Codex: {url}\n")
    };

    emitter.event(json!({"kind": "text", "text": instructions})).await?;

    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut notices = 0_usize;

    loop {
        let value = timeout_at(deadline, jsonl::read::<Value>(&mut server.input, jsonl::MAX))
            .await
            .map_err(|_| denied("Codex sign-in timed out."))??
            .ok_or_else(|| denied("Codex app-server closed during sign-in."))?;

        if !valid_rpc(&value) {
            return Err(denied("Codex app-server returned an invalid JSON-RPC message."));
        }

        notices = notices.saturating_add(1);

        if notices > 4096 {
            return Err(denied("Codex sent too many messages during sign-in."));
        }

        if value["method"] != "account/login/completed" {
            if value.get("id").is_some() && value.get("method").is_some() {
                return Err(denied("Codex app-server sent an unsupported sign-in request."));
            }

            continue;
        }

        let params = &value["params"];

        if params["loginId"].as_str().is_some_and(|id| id != login_id) {
            continue;
        }

        if params["success"] == true {
            return Ok("Codex sign-in completed.".into());
        }

        return Err(denied("Codex sign-in failed."));
    }
}

pub fn session() -> Session {
    Session::new(binary(), codex_home())
}

pub struct Session {
    binary: OsString,
    home: Option<PathBuf>,
    server: Option<Server>,
}

fn context_usage(params: &Value) -> Option<ContextUsage> {
    let usage = &params["tokenUsage"];
    let used = usage["last"]["totalTokens"].as_u64()?;
    let limit = usage["modelContextWindow"].as_u64()?;

    (limit > 0).then_some(ContextUsage { used, limit })
}

impl Session {
    pub fn new(binary: OsString, home: Option<PathBuf>) -> Self {
        Self { binary, home, server: None }
    }

    pub async fn generate(
        &mut self,
        id: u64,
        input: ModelRequest,
        emitter: Emitter,
    ) -> krabb_core::Result<Option<Response>> {
        if self.server.is_none() {
            let mut server = Server::start_with(self.binary.clone(), self.home.clone()).await?;

            server.initialize().await?;

            self.server = Some(server);
        }

        let result = generate_on(self.server.as_mut().unwrap(), id, input, emitter).await;

        if result.is_err() {
            self.server.take();
        }

        result
    }
}

async fn generate_on(
    server: &mut Server,
    id: u64,
    input: ModelRequest,
    mut emitter: Emitter,
) -> krabb_core::Result<Option<Response>> {
    let account = server.call("account/read", json!({})).await?;

    if account["account"].is_null() {
        return Err(denied("Codex is not signed in, so run `krabb codex login` first."));
    }

    let summary = input.generation.is_some_and(|value| value.summary);
    let specs = if summary { &[][..] } else { input.tools.as_slice() };

    let tools = dynamic_tools(specs)?;
    let allowed = specs.iter().map(|tool| tool.name.clone()).collect();
    let root = workspace(input.workspace.as_deref())?;
    let root = root.to_string_lossy().into_owned();
    let instructions = instructions(&input.messages)?;
    let tool_guidance = tool_guidance(specs);
    let config = server.call("config/read", json!({"includeLayers": false, "cwd": root})).await?;
    let mcp_servers = disabled_mcp(&config)?;

    let model = crate::model::resolve(&input.model);

    let thread = server
        .call(
            "thread/start",
            json!({
                "cwd": root.clone(),
                "runtimeWorkspaceRoots": [root.clone()],
                "model": model,
                "ephemeral": true,
                "approvalPolicy": "on-request",
                "sandbox": "read-only",
                "dynamicTools": tools,
                "developerInstructions": developer_instructions(
                    &tool_guidance,
                    &instructions,
                    summarized(&input.messages)
                ),
                "config": {
                    "web_search": if input.generation.is_some_and(|value| value.search && !value.summary) { "live" } else { "disabled" },
                    "features": {
                        "shell_tool": false,
                        "browser_use": false,
                        "computer_use": false,
                        "view_image": false
                    },

                    "mcp_servers": mcp_servers
                }
            }),
        )
        .await?;

    let thread_id = thread["thread"]["id"]
        .as_str()
        .ok_or_else(|| denied("Codex did not return a thread identifier."))?;

    let input_items = prompt(&input.messages)?;

    let started = server
        .call(
            "turn/start",
            json!({
                "threadId": thread_id,
                "model": model,
                "input": input_items,
                "approvalPolicy": "on-request",
                "sandboxPolicy": {"type": "readOnly", "networkAccess": false},
                "runtimeWorkspaceRoots": [root]
            }),
        )
        .await?;

    let turn_id = started["turn"]["id"]
        .as_str()
        .or_else(|| started["turnId"].as_str())
        .ok_or_else(|| denied("Codex did not return a turn identifier."))?;

    let text = server.turn(thread_id, turn_id, &allowed, &mut emitter).await?;

    let context_usage = server.context_usage;

    let response = Response::ok(
        id,
        serde_json::to_value(ModelReply {
            timing: None,
            text,
            stop: "stop".into(),
            input: None,
            output: None,
            context_usage,
            events: Vec::new(),
        })?,
    );

    if serde_json::to_vec(&response)?.len().saturating_add(1) > jsonl::MAX {
        return Err(denied("Codex response exceeded the protocol frame limit."));
    }

    Ok(Some(response))
}

struct Server {
    child: Child,
    /// An npm install runs Codex as node under cmd.exe, so the whole tree ends with the server.
    #[cfg(windows)]
    _tree: Option<krabb_process::TerminalJob>,
    input: BufReader<ChildStdout>,
    output: ChildStdin,
    next: u64,
    failed_tool_calls: BTreeSet<String>,
    /// Requests that showed tool images as turn input, whose refusal is only logged.
    steers: BTreeSet<u64>,
    context_usage: Option<ContextUsage>,
}

#[cfg(test)]
// Some fixtures here serve only Unix tests.
#[cfg_attr(not(unix), allow(unused_imports, dead_code))]
mod tests;
