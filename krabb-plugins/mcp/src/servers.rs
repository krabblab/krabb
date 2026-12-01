//! MCP servers the owner connects, and their tools offered to Krabb's model.
//!
//! The owner adds a server with `krabb mcp add`, which also discovers its tools. They are kept in
//! the plugin's private data folder, so listing tools never waits on a server, and each call goes
//! to the server through the same bridge as the `stdio` and `http` methods.

use super::*;

use krabb_core::types::{TEXT_LIMIT, ToolContent, ToolResult, ToolSpec};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The most servers, and tools per server, Krabb keeps.
const SERVER_LIMIT: usize = 32;
const TOOL_LIMIT: usize = 64;

/// The most tools offered to the model across all servers, so they cannot crowd its context.
const OFFERED_LIMIT: usize = 128;

/// The largest schema and description kept for one tool, so a server cannot flood the model.
const SCHEMA_LIMIT: usize = 16 * 1024;
const DESCRIPTION_LIMIT: usize = 1024;

/// The largest registry file read back.
const REGISTRY_LIMIT: u64 = 4 * 1024 * 1024;

const PREFIX: &str = "mcp_";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub(crate) enum Transport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tool {
    /// The name Krabb's model calls, `mcp_<server>_<tool>`.
    pub(crate) name: String,
    /// The name the server knows the tool by.
    pub(crate) remote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) schema: Value,
}

// A flattened transport cannot refuse unknown fields, so the server entry accepts them.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Server {
    pub(crate) name: String,
    #[serde(flatten)]
    pub(crate) transport: Transport,
    #[serde(default)]
    pub(crate) tools: Vec<Tool>,
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registry {
    #[serde(default)]
    pub(crate) servers: Vec<Server>,
}

/// Where the registry lives, inside the Krabb home the host gave this plugin.
fn path() -> krabb_core::Result<PathBuf> {
    std::env::var_os("KRABB_HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join("data/plugins/mcp/servers.json"))
        .ok_or_else(|| denied("The MCP plugin needs KRABB_HOME to keep its servers"))
}

impl Registry {
    pub(crate) fn load() -> krabb_core::Result<Self> {
        match krabb_file::load(path()?, REGISTRY_LIMIT)? {
            Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
            None => Ok(Self::default()),
        }
    }

    fn save(&self) -> krabb_core::Result<()> {
        let path = path()?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // The registry can hold a server's bearer token, so only the owner may read it.
        krabb_file::save(&path, serde_json::to_vec_pretty(self)?)?;
        krabb_file::private(&path)?;

        Ok(())
    }

    pub(crate) fn specs(&self) -> Vec<ToolSpec> {
        self.servers
            .iter()
            .flat_map(|server| &server.tools)
            .take(OFFERED_LIMIT)
            .map(|tool| ToolSpec {
                name: tool.name.clone(),
                description: tool.description.clone(),
                schema: tool.schema.clone(),
            })
            .collect()
    }

    fn find(&self, tool: &str) -> Option<(&Server, &Tool)> {
        self.servers.iter().find_map(|server| {
            server
                .tools
                .iter()
                .find(|candidate| candidate.name == tool)
                .map(|found| (server, found))
        })
    }
}

/// Sends one MCP request to SERVER and returns its result. HTTP servers get the initialize
/// handshake first, as stdio children already do.
async fn exchange(
    client: &Client,
    transport: &Transport,
    method: &str,
    params: Value,
) -> krabb_core::Result<Value> {
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});

    let response = match transport {
        Transport::Stdio { command, args } => {
            stdio(&json!({"approved": true, "command": command, "args": args, "request": request}))
                .await?
        }

        Transport::Http { url, token } => {
            let initialize = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": VERSION,
                "capabilities": {},
                "clientInfo": {"name": "krabb", "version": env!("CARGO_PKG_VERSION")}
            }});

            let started =
                http(client, &json!({"url": url, "token": token, "request": initialize})).await?;

            if started.get("error").is_some() {
                return Err(denied("The MCP server refused to initialize"));
            }

            let session = started["session_id"].clone();
            let version = started["result"]["protocolVersion"].clone();
            let base = json!({"url": url, "token": token, "session_id": session,
                "protocol_version": version});

            let mut note = base.clone();

            note["request"] = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            http(client, &note).await?;

            let mut call = base;

            call["request"] = request;
            http(client, &call).await?
        }
    };

    if let Some(error) = response.get("error") {
        return Err(denied(format!(
            "The MCP server refused {method}: {}",
            error["message"].as_str().unwrap_or("request failed")
        )));
    }

    Ok(response.get("result").cloned().unwrap_or(Value::Null))
}

/// The server's tools, bounded and named for Krabb.
async fn discover(
    client: &Client,
    server: &str,
    transport: &Transport,
) -> krabb_core::Result<Vec<Tool>> {
    let listed = exchange(client, transport, "tools/list", json!({})).await?;
    let mut tools = Vec::new();

    for tool in listed["tools"].as_array().into_iter().flatten().take(TOOL_LIMIT) {
        let Some(remote) = tool["name"].as_str().filter(|name| !name.is_empty()) else {
            continue;
        };

        let schema = tool.get("inputSchema").cloned().unwrap_or(json!({"type": "object"}));

        if serde_json::to_vec(&schema)?.len() > SCHEMA_LIMIT || schema["type"] != "object" {
            continue;
        }

        let description = tool["description"]
            .as_str()
            .map(|text| text.chars().take(DESCRIPTION_LIMIT).collect::<String>());

        tools.push(Tool {
            name: tool_name(server, remote),
            remote: remote.to_owned(),
            description,
            schema,
        });
    }

    tools.dedup_by(|a, b| a.name == b.name);

    Ok(tools)
}

/// `mcp_<server>_<tool>` with only lowercase letters, digits, and underscores, as Krabb's tools
/// are named.
pub(crate) fn tool_name(server: &str, tool: &str) -> String {
    let clean = |text: &str| {
        text.chars()
            .map(|character| match character {
                'a'..='z' | '0'..='9' => character,
                'A'..='Z' => character.to_ascii_lowercase(),
                _ => '_',
            })
            .collect::<String>()
    };

    format!("{PREFIX}{}_{}", clean(server), clean(tool))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Runs one of Krabb's MCP tools on its server.
pub(crate) async fn call(client: &Client, tool: &str, params: &Value) -> krabb_core::Result<Value> {
    let registry = Registry::load()?;

    let (server, found) = registry
        .find(tool)
        .ok_or_else(|| denied(format!("The MCP tool {tool} is not connected")))?;

    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    let result = exchange(
        client,
        &server.transport,
        "tools/call",
        json!({"name": found.remote, "arguments": arguments}),
    )
    .await?;

    Ok(serde_json::to_value(result_content(&result))?)
}

/// The MCP result as Krabb tool content: text and images, within the host's limits.
pub(crate) fn result_content(result: &Value) -> ToolResult {
    let mut content = Vec::new();

    for item in result["content"].as_array().into_iter().flatten().take(8) {
        match item["type"].as_str() {
            Some("text") => {
                let text = item["text"].as_str().unwrap_or_default();

                content.push(ToolContent::Text { text: clip(text, TEXT_LIMIT) });
            }

            Some("image") => {
                let (Some(data), Some(mime)) = (item["data"].as_str(), item["mimeType"].as_str())
                else {
                    continue;
                };

                content.push(ToolContent::Image {
                    uri: format!("data:{mime};base64,{data}"),
                    alt: None,
                });
            }

            _ => {}
        }
    }

    if content.is_empty() {
        content.push(ToolContent::Text { text: "The MCP tool returned no text.".into() });
    }

    // A tool error is the server's answer, so the model sees it as the result.
    if result["isError"] == true
        && let Some(ToolContent::Text { text }) = content.first_mut()
    {
        *text = clip(&format!("The MCP tool reported an error: {text}"), TEXT_LIMIT);
    }

    ToolResult { content, metadata: None }
}

fn clip(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);

    while !text.is_char_boundary(end) {
        end -= 1;
    }

    text[..end].to_owned()
}

/// Runs `krabb mcp <subcommand>` and returns the text to show.
pub(crate) async fn command(client: &Client, args: &[Value]) -> krabb_core::Result<String> {
    let args = args.iter().filter_map(Value::as_str).collect::<Vec<_>>();

    match args.as_slice() {
        ["add", name, rest @ ..] => add(client, name, rest).await,
        ["remove", name] => remove(name),
        ["refresh", rest @ ..] => refresh(client, rest).await,
        ["list"] | [] => list(),

        _ => {
            Err(denied("Unknown mcp command.\nUse `krabb mcp add`, `list`, `refresh`, or `remove`"))
        }
    }
}

async fn add(client: &Client, name: &str, rest: &[&str]) -> krabb_core::Result<String> {
    if !valid_name(name) {
        return Err(denied(
            "An MCP server name uses lowercase letters, digits, or hyphens.\nChoose another name",
        ));
    }

    let transport = transport(rest)?;
    let mut registry = Registry::load()?;

    if registry.servers.iter().any(|server| server.name == name) {
        return Err(denied(format!(
            "An MCP server named {name} is already connected.\nRemove it first, or refresh it"
        )));
    }

    if registry.servers.len() >= SERVER_LIMIT {
        return Err(denied(format!(
            "Krabb keeps at most {SERVER_LIMIT} MCP servers.\nRemove one first"
        )));
    }

    let tools = discover(client, name, &transport).await?;
    let count = tools.len();
    let offered = registry.servers.iter().map(|server| server.tools.len()).sum::<usize>();

    if offered + count > OFFERED_LIMIT {
        return Err(denied(format!(
            "Krabb offers at most {OFFERED_LIMIT} MCP tools, and {name} would pass that.
Remove              a server first"
        )));
    }

    registry.servers.push(Server { name: name.to_owned(), transport, tools });
    registry.save()?;

    Ok(format!(
        "✓ Connected MCP server {name} with {count} tools.\nRestart Krabb with `krabb service \
         restart` so the model can use them.\n"
    ))
}

/// The transport the options after the name describe.
fn transport(rest: &[&str]) -> krabb_core::Result<Transport> {
    match rest {
        ["--url", url, more @ ..] => {
            if !safe_url(url) {
                return Err(denied(
                    "An MCP URL must use HTTPS, or HTTP on loopback.\nUse another URL",
                ));
            }

            let token = match more {
                [] => None,
                ["--token", token] if !token.is_empty() => Some((*token).to_owned()),
                _ => return Err(denied("Use --token TOKEN after --url URL")),
            };

            Ok(Transport::Http { url: (*url).to_owned(), token })
        }

        ["--command", command, args @ ..] if !command.trim().is_empty() => Ok(Transport::Stdio {
            command: (*command).to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }),

        _ => Err(denied(
            "Give the server's transport.\nUse --command PROGRAM [ARGS...] or --url URL [--token \
             TOKEN]",
        )),
    }
}

fn remove(name: &str) -> krabb_core::Result<String> {
    let mut registry = Registry::load()?;
    let before = registry.servers.len();

    registry.servers.retain(|server| server.name != name);

    if registry.servers.len() == before {
        return Err(denied(format!("No MCP server is named {name}.\nRun `krabb mcp list`")));
    }

    registry.save()?;

    Ok(format!(
        "✓ Removed MCP server {name}.\nRestart Krabb with `krabb service restart` so its tools \
         leave the model.\n"
    ))
}

async fn refresh(client: &Client, names: &[&str]) -> krabb_core::Result<String> {
    let mut registry = Registry::load()?;
    let mut lines = String::new();

    for server in &mut registry.servers {
        if !names.is_empty() && !names.contains(&server.name.as_str()) {
            continue;
        }

        server.tools = discover(client, &server.name, &server.transport).await?;
        lines.push_str(&format!(
            "✓ Refreshed MCP server {} with {} tools.\n",
            server.name,
            server.tools.len()
        ));
    }

    registry.save()?;

    if lines.is_empty() {
        return Ok("No MCP server matched.\nRun `krabb mcp list`.\n".into());
    }

    Ok(lines)
}

fn list() -> krabb_core::Result<String> {
    let registry = Registry::load()?;

    if registry.servers.is_empty() {
        return Ok("No MCP servers are connected.\nAdd one with `krabb mcp add`.\n".into());
    }

    let mut lines = String::new();

    for server in &registry.servers {
        let place = match &server.transport {
            Transport::Stdio { command, .. } => command.clone(),
            Transport::Http { url, .. } => url.clone(),
        };

        lines.push_str(&format!("{}: {} tools from {place}\n", server.name, server.tools.len()));
    }

    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_registry_reads_back_with_both_transports() {
        let registry = Registry {
            servers: vec![
                Server {
                    name: "local".into(),
                    transport: Transport::Stdio { command: "server".into(), args: vec![] },
                    tools: vec![],
                },
                Server {
                    name: "remote".into(),
                    transport: Transport::Http { url: "https://x.example".into(), token: None },
                    tools: vec![],
                },
            ],
        };

        let text = serde_json::to_vec(&registry).unwrap();

        assert_eq!(serde_json::from_slice::<Registry>(&text).unwrap(), registry);
    }

    #[test]
    fn tools_are_named_for_krabb_whatever_the_server_calls_them() {
        assert_eq!(tool_name("files", "read_file"), "mcp_files_read_file");
        assert_eq!(tool_name("my-server", "Search.Docs"), "mcp_my_server_search_docs");
    }

    #[test]
    fn a_server_needs_one_transport_with_safe_settings() {
        let stdio = transport(&["--command", "npx", "-y", "server"]).unwrap();

        assert_eq!(
            stdio,
            Transport::Stdio { command: "npx".into(), args: vec!["-y".into(), "server".into()] }
        );

        let http = transport(&["--url", "https://tools.example/mcp", "--token", "t"]).unwrap();

        assert_eq!(
            http,
            Transport::Http { url: "https://tools.example/mcp".into(), token: Some("t".into()) }
        );

        for wrong in [
            &["--url", "http://tools.example/mcp"][..],
            &["--url", "https://tools.example/mcp", "--token"],
            &["--command", " "],
            &[],
        ] {
            assert!(transport(wrong).is_err(), "{wrong:?}");
        }

        assert!(valid_name("docs-2") && !valid_name("Docs") && !valid_name(""));
    }

    #[test]
    fn results_keep_text_and_images_and_mark_errors() {
        let result = result_content(&json!({"content": [
            {"type": "text", "text": "Found 3 files."},
            {"type": "image", "data": "aGk=", "mimeType": "image/png"},
            {"type": "resource", "resource": {}}
        ]}));

        assert_eq!(
            result.content,
            vec![
                ToolContent::Text { text: "Found 3 files.".into() },
                ToolContent::Image { uri: "data:image/png;base64,aGk=".into(), alt: None },
            ]
        );

        let failed = result_content(&json!({"isError": true,
            "content": [{"type": "text", "text": "No such file."}]}));

        assert_eq!(
            failed.content,
            vec![ToolContent::Text {
                text: "The MCP tool reported an error: No such file.".into()
            }]
        );

        let empty = result_content(&json!({}));

        assert_eq!(empty.content.len(), 1);

        let long =
            result_content(&json!({"content": [{"type": "text", "text": "é".repeat(TEXT_LIMIT)}]}));

        let ToolContent::Text { text } = &long.content[0] else { panic!("text expected") };

        assert!(text.len() <= TEXT_LIMIT);
    }
}
