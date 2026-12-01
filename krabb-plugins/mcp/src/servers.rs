//! MCP servers the owner connects, and their tools offered to Krabb's model.
//!
//! The owner adds a server with `krabb mcp add`, which also discovers its tools. They are kept in
//! the plugin's private data folder, so listing tools never waits on a server, and each call goes
//! to the server through the same bridge as the `stdio` and `http` methods.

use super::*;

use krabb_core::types::{TEXT_LIMIT, ToolContent, ToolResult, ToolSpec};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

/// The most servers, and tools per server, Krabb keeps.
const SERVER_LIMIT: usize = 32;
const TOOL_LIMIT: usize = 64;

/// The most tools offered to the model across all servers, so they cannot crowd its context.
const OFFERED_LIMIT: usize = 128;

/// The most pages of a server's tool list read, as a bound on a server that never ends it.
const PAGE_LIMIT: usize = 8;

/// The largest schema and description kept for one tool, so a server cannot flood the model.
const SCHEMA_LIMIT: usize = 16 * 1024;
const DESCRIPTION_LIMIT: usize = 1024;

/// The longest tool name the host accepts.
const NAME_LIMIT: usize = 128;

/// The largest image the host accepts in a tool result, decoded.
const IMAGE_LIMIT: usize = 4 * 1024 * 1024;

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

impl Tool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name.clone(),
            description: self.description.clone(),
            schema: self.schema.clone(),
        }
    }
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
        Self::load_at(&path()?)
    }

    fn load_at(path: &std::path::Path) -> krabb_core::Result<Self> {
        match krabb_file::load(path, REGISTRY_LIMIT)? {
            Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
            None => Ok(Self::default()),
        }
    }

    fn save(&self, path: &std::path::Path) -> krabb_core::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;

            // The registry can hold a bearer token, so even its folder is the owner's alone.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;

                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }

        krabb_file::save(path, serde_json::to_vec_pretty(self)?)?;
        krabb_file::private(path)?;

        Ok(())
    }

    /// The tools offered to the model, each checked as the host checks it, so a file edited by
    /// hand cannot offer one the host would refuse.
    pub(crate) fn specs(&self) -> Vec<ToolSpec> {
        let mut seen = BTreeSet::new();

        self.servers
            .iter()
            .flat_map(|server| &server.tools)
            .map(Tool::spec)
            .filter(|spec| spec.validate().is_ok() && seen.insert(spec.name.clone()))
            .take(OFFERED_LIMIT)
            .collect()
    }

    /// The tool called TOOL, among those `specs` could offer, so the two never disagree.
    fn find(&self, tool: &str) -> Option<(&Server, &Tool)> {
        self.servers.iter().find_map(|server| {
            server
                .tools
                .iter()
                .find(|candidate| candidate.name == tool && candidate.spec().validate().is_ok())
                .map(|found| (server, found))
        })
    }

    /// The tool names other servers already offer.
    fn taken(&self, except: &str) -> BTreeSet<String> {
        self.servers
            .iter()
            .filter(|server| server.name != except)
            .flat_map(|server| server.tools.iter().map(|tool| tool.name.clone()))
            .collect()
    }

    fn offered(&self, except: &str) -> usize {
        self.servers
            .iter()
            .filter(|server| server.name != except)
            .map(|server| server.tools.len())
            .sum()
    }
}

/// Sends one MCP request to SERVER and returns its result, within one deadline for the whole
/// exchange. HTTP servers get the initialize handshake first, as stdio children already do.
async fn exchange(
    client: &Client,
    transport: &Transport,
    method: &str,
    params: Value,
) -> krabb_core::Result<Value> {
    // The bridge keeps its own deadline per request, so this one only bounds the whole exchange.
    timeout(DEADLINE * 2, exchange_within(client, transport, method, params))
        .await
        .map_err(|_| denied("The MCP server took too long to answer"))?
}

async fn exchange_within(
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

            if started.get("error").is_some() || started["result"]["protocolVersion"] != VERSION {
                return Err(denied(
                    "The MCP server refused to initialize or uses another protocol version",
                ));
            }

            let base = json!({"url": url, "token": token, "session_id": started["session_id"],
                "protocol_version": VERSION});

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

/// The server's tools, each one the host would accept and none whose name another server's
/// tools already use.
async fn discover(
    client: &Client,
    server: &str,
    transport: &Transport,
    taken: &BTreeSet<String>,
) -> krabb_core::Result<Vec<Tool>> {
    let mut listed = Vec::new();
    let mut cursor = Value::Null;

    for _ in 0..PAGE_LIMIT {
        let params = if cursor.is_null() { json!({}) } else { json!({"cursor": cursor}) };

        let page = exchange(client, transport, "tools/list", params).await?;

        listed.extend(page["tools"].as_array().into_iter().flatten().cloned());
        cursor = page["nextCursor"].clone();

        // Some listed tools may be left out, so reading stops at a looser count.
        if cursor.is_null() || listed.len() >= TOOL_LIMIT * 4 {
            break;
        }
    }

    let mut names = taken.clone();
    let mut tools = Vec::new();

    for tool in &listed {
        if tools.len() == TOOL_LIMIT {
            break;
        }

        if let Some(kept) = keep(server, tool)
            && names.insert(kept.name.clone())
        {
            tools.push(kept);
        }
    }

    Ok(tools)
}

/// A listed tool as Krabb offers it, or nothing when the host would refuse it.
fn keep(server: &str, tool: &Value) -> Option<Tool> {
    let remote = tool["name"].as_str().filter(|name| !name.is_empty())?;
    let name = tool_name(server, remote);

    let mut schema = tool.get("inputSchema").cloned().unwrap_or(json!({"type": "object"}));

    // A tool without arguments may omit its properties, which the host requires.
    if schema.is_object() && schema.get("properties").is_none() {
        schema["properties"] = json!({});
    }

    let description =
        tool["description"].as_str().map(|text| text.chars().take(DESCRIPTION_LIMIT).collect());

    let spec = ToolSpec { name: name.clone(), description, schema };

    let fits = name.len() <= NAME_LIMIT
        && serde_json::to_vec(&spec.schema).is_ok_and(|bytes| bytes.len() <= SCHEMA_LIMIT);

    (fits && spec.validate().is_ok()).then(|| Tool {
        name,
        remote: remote.to_owned(),
        description: spec.description,
        schema: spec.schema,
    })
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
    call_at(client, &path()?, tool, params).await
}

async fn call_at(
    client: &Client,
    at: &std::path::Path,
    tool: &str,
    params: &Value,
) -> krabb_core::Result<Value> {
    let registry = Registry::load_at(at)?;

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

    // A tool error is the server's answer, so the model sees it as the result, marked.
    if result["isError"] == true {
        content.push(ToolContent::Text { text: "The MCP tool reported an error.".into() });
    }

    for item in result["content"].as_array().into_iter().flatten() {
        if content.len() == 8 {
            break;
        }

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

                // The host refuses a whole result for one image it cannot show, so such an
                // image is left out instead.
                if !mime.starts_with("image/") || data.len() / 4 * 3 > IMAGE_LIMIT {
                    continue;
                }

                content.push(ToolContent::Image {
                    uri: format!("data:{mime};base64,{data}"),
                    alt: None,
                });
            }

            _ => {}
        }
    }

    let marked = usize::from(result["isError"] == true);

    // Nothing usable came back, so structured content or a note stands in.
    if content.len() == marked {
        let text = match result.get("structuredContent") {
            Some(structured) => clip(&structured.to_string(), TEXT_LIMIT),
            None => "The MCP tool returned no text.".into(),
        };

        content.push(ToolContent::Text { text });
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
    command_at(client, &path()?, args).await
}

async fn command_at(
    client: &Client,
    at: &std::path::Path,
    args: &[Value],
) -> krabb_core::Result<String> {
    let args = args.iter().filter_map(Value::as_str).collect::<Vec<_>>();

    match args.as_slice() {
        ["add", name, rest @ ..] => add(client, at, name, rest).await,
        ["remove", name] => remove(at, name),
        ["refresh", rest @ ..] => refresh(client, at, rest).await,
        ["list"] | [] => list(at),

        _ => Err(denied(
            "That is not an mcp command.\nRun `krabb mcp add`, `krabb mcp list`, `krabb mcp \
             refresh`, or `krabb mcp remove`",
        )),
    }
}

async fn add(
    client: &Client,
    at: &std::path::Path,
    name: &str,
    rest: &[&str],
) -> krabb_core::Result<String> {
    if !valid_name(name) {
        return Err(denied(
            "An MCP server name uses up to 32 lowercase letters, digits, or hyphens.\nRun `krabb \
             mcp add` with such a name",
        ));
    }

    let transport = transport(rest)?;
    let mut registry = Registry::load_at(at)?;

    if registry.servers.iter().any(|server| server.name == name) {
        return Err(denied(format!(
            "An MCP server named {name} is already connected.\nRun `krabb mcp refresh {name}`, \
             or `krabb mcp remove {name}` first"
        )));
    }

    if registry.servers.len() >= SERVER_LIMIT {
        return Err(denied(format!(
            "Krabb keeps at most {SERVER_LIMIT} MCP servers.\nRun `krabb mcp remove <name>` first"
        )));
    }

    let tools = discover(client, name, &transport, &registry.taken(name)).await?;

    if registry.offered(name) + tools.len() > OFFERED_LIMIT {
        return Err(denied(format!(
            "Krabb offers at most {OFFERED_LIMIT} MCP tools, and {name} would pass that.\nRun \
             `krabb mcp remove <name>` first"
        )));
    }

    let count = tools.len();

    registry.servers.push(Server { name: name.to_owned(), transport, tools });
    registry.save(at)?;

    Ok(format!(
        "✓ Connected MCP server {name} with {count} tools.\nRestart Krabb with `krabb service \
         restart` so the model can use them."
    ))
}

/// The transport the options after the name describe.
fn transport(rest: &[&str]) -> krabb_core::Result<Transport> {
    match rest {
        ["--url", url, more @ ..] => {
            if !safe_url(url) {
                return Err(denied(
                    "An MCP URL must use HTTPS, or HTTP on loopback.\nRun `krabb mcp add` with \
                     such a URL",
                ));
            }

            let token = match more {
                [] => None,
                ["--token", token] if !token.is_empty() => Some((*token).to_owned()),

                _ => {
                    return Err(denied(
                        "A token follows --url.\nRun `krabb mcp add <name> --url URL --token TOKEN`",
                    ));
                }
            };

            Ok(Transport::Http { url: (*url).to_owned(), token })
        }

        ["--command", command, args @ ..] if !command.trim().is_empty() => Ok(Transport::Stdio {
            command: (*command).to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }),

        _ => Err(denied(
            "An MCP server needs a transport.\nRun `krabb mcp add <name> --command PROGRAM \
             [ARGS...]` or `krabb mcp add <name> --url URL`",
        )),
    }
}

fn remove(at: &std::path::Path, name: &str) -> krabb_core::Result<String> {
    let mut registry = Registry::load_at(at)?;
    let before = registry.servers.len();

    registry.servers.retain(|server| server.name != name);

    if registry.servers.len() == before {
        return Err(denied(format!("No MCP server is named {name}.\nRun `krabb mcp list`")));
    }

    registry.save(at)?;

    Ok(format!(
        "✓ Removed MCP server {name}.\nRestart Krabb with `krabb service restart` so its tools \
         leave the model."
    ))
}

/// Rediscovers each named server, or all of them. One server's failure is reported and leaves
/// its saved tools as they were.
async fn refresh(
    client: &Client,
    at: &std::path::Path,
    names: &[&str],
) -> krabb_core::Result<String> {
    let mut registry = Registry::load_at(at)?;
    let mut lines = Vec::new();

    let chosen = registry
        .servers
        .iter()
        .filter(|server| names.is_empty() || names.contains(&server.name.as_str()))
        .map(|server| (server.name.clone(), server.transport.clone()))
        .collect::<Vec<_>>();

    for (name, transport) in chosen {
        let found = discover(client, &name, &transport, &registry.taken(&name)).await;

        match found {
            Ok(tools) if registry.offered(&name) + tools.len() <= OFFERED_LIMIT => {
                lines.push(format!("✓ Refreshed MCP server {name} with {} tools.", tools.len()));

                if let Some(server) = registry.servers.iter_mut().find(|server| server.name == name) {
                    server.tools = tools;
                }
            }

            Ok(_) => lines.push(format!(
                "MCP server {name} now lists more tools than Krabb offers, so it kept its tools.\nRun `krabb mcp remove <name>` for another server, then refresh again."
            )),

            Err(error) => lines.push(format!(
                "MCP server {name} could not be refreshed: {error}\nCheck the server, then run `krabb mcp refresh {name}` again."
            )),
        }
    }

    registry.save(at)?;

    if lines.is_empty() {
        return Ok("No MCP server matched.\nRun `krabb mcp list` to see them.".into());
    }

    Ok(lines.join("\n"))
}

fn list(at: &std::path::Path) -> krabb_core::Result<String> {
    let registry = Registry::load_at(at)?;

    if registry.servers.is_empty() {
        return Ok("No MCP servers are connected.\nAdd one with `krabb mcp add`.".into());
    }

    let lines = registry
        .servers
        .iter()
        .map(|server| {
            let place = match &server.transport {
                Transport::Stdio { command, .. } => command.clone(),
                Transport::Http { url, .. } => url.clone(),
            };

            format!("MCP server {} offers {} tools from {place}.", server.name, server.tools.len())
        })
        .collect::<Vec<_>>();

    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registry in a fresh folder of its own, so tests never share one.
    #[cfg(unix)]
    fn registry(label: &str) -> PathBuf {
        let folder = std::env::temp_dir()
            .join(format!("krabb-mcp-{label}-{}", std::process::id()))
            .join("data/plugins/mcp");

        let _ = std::fs::remove_dir_all(&folder);

        folder.join("servers.json")
    }

    #[cfg(unix)]
    fn fixture() -> Vec<String> {
        vec![
            "add".into(),
            "local".into(),
            "--command".into(),
            "python3".into(),
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/server.py").into(),
        ]
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn commands_connect_list_refresh_and_remove_a_server() {
        let client = Client::new();
        let at = registry("commands");
        let run = |args: Vec<String>| {
            let client = client.clone();
            let at = at.clone();

            async move {
                let args = args.into_iter().map(Value::from).collect::<Vec<_>>();

                command_at(&client, &at, &args).await
            }
        };

        let added = run(fixture()).await.unwrap();

        assert!(added.starts_with("✓ Connected MCP server local with 3 tools."), "{added}");
        assert!(run(fixture()).await.unwrap_err().to_string().contains("already connected"));
        assert!(run(vec!["list".into()]).await.unwrap().contains("offers 3 tools"));

        let refreshed = run(vec!["refresh".into()]).await.unwrap();

        assert!(refreshed.contains("Refreshed MCP server local with 3 tools"), "{refreshed}");
        assert!(
            run(vec!["refresh".into(), "other".into()]).await.unwrap().contains("No MCP server")
        );

        let echoed = call_at(&client, &at, "mcp_local_echo", &json!({"arguments": {"text": "hi"}}))
            .await
            .unwrap();

        assert_eq!(echoed["content"][0]["text"], "echo: hi");
        assert!(call_at(&client, &at, "mcp_local_missing", &json!({})).await.is_err());
        assert!(run(vec!["remove".into(), "local".into()]).await.unwrap().contains("Removed"));
        assert!(run(vec!["remove".into(), "local".into()]).await.is_err());
        assert!(run(vec!["list".into()]).await.unwrap().contains("No MCP servers"));
        assert!(run(vec!["unknown".into()]).await.is_err());

        for bad in [
            vec!["add".into(), "Bad".into(), "--command".into(), "x".into()],
            vec!["add".into(), "web".into(), "--url".into(), "http://example.com".into()],
        ] {
            assert!(run(bad).await.is_err());
        }

        let mode =
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&at).unwrap().permissions());

        assert_eq!(mode & 0o777, 0o600);
    }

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
    fn only_tools_the_host_accepts_are_kept() {
        let plain = keep("docs", &json!({"name": "ping"})).unwrap();

        assert_eq!(plain.schema, json!({"type": "object", "properties": {}}));

        let optional = json!({"name": "find", "inputSchema": {"type": "object", "properties": {
            "limit": {"anyOf": [{"type": "integer"}, {"type": "null"}]}
        }}});

        assert!(keep("docs", &optional).is_none());
        assert!(keep("docs", &json!({"name": "x".repeat(200)})).is_none());
        assert!(keep("docs", &json!({"description": "no name"})).is_none());
    }

    #[test]
    fn offered_tools_never_repeat_a_name() {
        let tool = |name: &str| Tool {
            name: name.into(),
            remote: name.into(),
            description: None,
            schema: json!({"type": "object", "properties": {}}),
        };

        let server = |name: &str, tools| Server {
            name: name.into(),
            transport: Transport::Stdio { command: "x".into(), args: vec![] },
            tools,
        };

        let registry = Registry {
            servers: vec![
                server("a-b", vec![tool("mcp_a_b_c"), tool("mcp_a_b_d")]),
                server("a", vec![tool("mcp_a_b_c")]),
            ],
        };

        let names = registry.specs().into_iter().map(|spec| spec.name).collect::<Vec<_>>();

        assert_eq!(names, ["mcp_a_b_c", "mcp_a_b_d"]);
        assert_eq!(registry.taken("a"), BTreeSet::from(["mcp_a_b_c".into(), "mcp_a_b_d".into()]));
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
            "content": [{"type": "image", "data": "aGk=", "mimeType": "image/png"}]}));

        assert_eq!(
            failed.content[0],
            ToolContent::Text { text: "The MCP tool reported an error.".into() }
        );

        assert_eq!(failed.content.len(), 2);

        let refused = result_content(&json!({"content": [
            {"type": "image", "data": "aGk=", "mimeType": "text/html"}
        ], "structuredContent": {"count": 3}}));

        assert_eq!(refused.content, vec![ToolContent::Text { text: "{\"count\":3}".into() }]);

        let empty = result_content(&json!({}));

        assert_eq!(empty.content.len(), 1);

        let long =
            result_content(&json!({"content": [{"type": "text", "text": "é".repeat(TEXT_LIMIT)}]}));

        let ToolContent::Text { text } = &long.content[0] else { panic!("text expected") };

        assert!(text.len() <= TEXT_LIMIT);
    }
}
