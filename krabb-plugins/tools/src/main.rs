#![forbid(unsafe_code)]

mod confinement;
mod fetch;
mod patch;
mod processes;
mod repository;
mod search;
mod shell;
mod visibility;

use std::sync::atomic::AtomicU64;

use std::{
    ffi::OsString,
    io::{ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use krabb_core::{
    plugin::serve_with,
    policy::{Policy, Shell},
    types::{Capability, Hello, Protocol, Request, Response, ToolSpec},
};

#[cfg(unix)]
use rustix::{
    fd::OwnedFd,
    fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, renameat, statat, unlinkat},
    process::{Pid, Signal, getpgrp, kill_process, kill_process_group},
};

use reqwest::{Url, header::ACCEPT};
use serde_json::json;

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::lookup_host,
    process::{Child, Command},
    sync::Semaphore,
    time::timeout,
};

use confinement::*;
use fetch::*;
use patch::*;
use processes::*;
use repository::*;
use search::*;
use shell::*;

const FRAME_HEADROOM: usize = 64 * 1024;
const FILE_LIMIT: usize = (krabb_core::jsonl::MAX - FRAME_HEADROOM) / 2;
const OUTPUT_LIMIT: usize = (krabb_core::jsonl::MAX - FRAME_HEADROOM) / 4;
const RESULT_LIMIT: usize = krabb_core::jsonl::MAX - FRAME_HEADROOM;
const ENTRY_LIMIT: usize = 10_000;
const HIT_LIMIT: usize = 10_000;
const SEARCH_NODES: usize = 20_000;
const SEARCH_DIRECTORIES: usize = 10_000;
const SEARCH_FILES: usize = 10_000;
const SEARCH_BYTES: u64 = 256 * 1024 * 1024;
const SEARCH_DEPTH: usize = 64;
const SEARCH_TIME: Duration = Duration::from_secs(10);
const FETCH_TIME: Duration = Duration::from_secs(15);
const FETCH_CONNECT_TIME: Duration = Duration::from_secs(3);
const FETCH_BODY_LIMIT: usize = 2 * 1024 * 1024;
const FETCH_TEXT_LIMIT: usize = 48 * 1024;
const FETCH_REDIRECT_LIMIT: usize = 3;

/// Shorter than the time the host waits for the call. At the same length the host gave up first
/// and restarted this plugin, which left an admin command running in its own session with nobody
/// to stop it or to say so.
const COMMAND_LIMIT: Duration = krabb_core::limits::SHELL_USUAL;
static SEARCHES: OnceLock<Arc<Semaphore>> = OnceLock::new();
static FETCHES: OnceLock<Arc<Semaphore>> = OnceLock::new();
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

fn main() -> std::process::ExitCode {
    // A command this program confines on Windows starts through it again.
    #[cfg(windows)]
    krabb_process::confined();

    // The host hands over the secret that names this machine's sandboxes.
    #[cfg(windows)]
    if let Some(key) = std::env::var_os(krabb_process::SANDBOX_KEY) {
        krabb_process::sandbox_key(&key.to_string_lossy());
    }

    // An approved admin command on Windows reaches the admin task through this program.
    #[cfg(windows)]
    krabb_process::elevation::requester();

    // The admin task trusts this process as the tools plugin, so no other plugin may use it.
    #[cfg(windows)]
    if let Err(error) = krabb_process::caller::shield() {
        eprintln!("Could not protect the tools plugin process: {error}");
        return std::process::ExitCode::FAILURE;
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,

        Err(error) => {
            eprintln!("Could not start tools plugin runtime: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        match tokio::spawn(krabb_log::run_plugin("tools", plugin_main())).await {
            Ok(code) => code,

            Err(error) => {
                eprintln!("Tools plugin task failed: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    })
}

async fn plugin_main() -> krabb_core::Result<()> {
    let root = std::env::var_os("KRABB_ROOT")
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_ROOT is not configured.".into()))?;

    let shell = match std::env::var("KRABB_SHELL").as_deref() {
        Ok("on") => Shell::On,
        Ok("ask") => Shell::Ask,
        _ => Shell::Off,
    };

    let sandbox = Sandbox::from_env()?;

    let reach = Reach::from_env()?;

    let policy = Arc::new(Policy { shell, root: Some(root) });

    serve_with(
        Hello {
            formats: vec![],
            protocol: Protocol::CURRENT,
            id: "tools".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Tool],
            commands: vec![],
        },
        move |request| {
            let policy = Arc::clone(&policy);
            let sandbox = sandbox.clone();
            let reach = reach.clone();

            async move {
                let placement = placement(sandbox.as_ref(), reach.as_ref());
                call_with_sandbox(&policy, request, placement).await
            }
        },
    )
    .await
}

#[cfg(test)]
async fn call(policy: &Policy, request: Request) -> krabb_core::Result<Option<Response>> {
    Box::pin(call_with_sandbox(policy, request, Placement::Host)).await
}

async fn call_with_sandbox(
    policy: &Policy,
    request: Request,
    placement: Placement<'_>,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let result = match method.as_str() {
        "visible" => {
            let permit = timeout(SEARCH_TIME, searches().acquire_owned())
                .await
                .map_err(|_| denied("File access exceeded the time limit."))?
                .map_err(|_| denied("File worker is unavailable."))?;
            let policy = policy.clone();
            timeout(
                SEARCH_TIME,
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    visibility::call(&policy, &params)
                }),
            )
            .await
            .map_err(|_| denied("File access exceeded the time limit."))?
            .map_err(|error| denied(format!("File worker failed: {error}")))??
        }

        "tools/list" => serde_json::json!({"tools": tool_specs(policy.shell != Shell::Off)}),

        "file_read" => {
            let workspace = workspace(params["workspace"].as_str())?;
            let path = confined(
                policy,
                params["path"].as_str().ok_or_else(|| denied("read.path is required"))?,
                workspace.as_deref(),
                false,
            )?;
            json!({
                "text": read_confined(&path).map_err(|error| denied(format!("Read failed: {error}")))?
            })
        }

        "file_write" => {
            let workspace = workspace(params["workspace"].as_str())?;
            let path = params["path"].as_str().ok_or_else(|| denied("write.path is required"))?;
            let text = params["text"].as_str().ok_or_else(|| denied("write.text is required"))?;

            if params["approve"].as_bool() != Some(true) {
                return Err(denied("Write approval is required"));
            }

            let path = confined(policy, path, workspace.as_deref(), true)?;
            write_confined(&path, text)
                .map_err(|error| denied(format!("Write failed: {error}")))?;
            json!({"ok": true})
        }

        "file_list" => {
            let workspace = workspace(params["workspace"].as_str())?;
            let path = confined(
                policy,
                params["path"].as_str().unwrap_or("."),
                workspace.as_deref(),
                false,
            )?;
            let mut items =
                list_confined(&path).map_err(|error| denied(format!("List failed: {error}")))?;
            items.sort();
            json!({"items": items})
        }

        "file_search" => {
            let path = params["path"].as_str().unwrap_or(".").to_owned();
            let needle = params["text"]
                .as_str()
                .ok_or_else(|| denied("search.text is required"))?
                .to_owned();
            let workspace = params["workspace"].as_str().map(str::to_owned);
            let policy = policy.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let permit = timeout(SEARCH_TIME, searches().acquire_owned())
                .await
                .map_err(|_| denied("Search exceeded the hard time limit"))?
                .map_err(|_| denied("Search worker is unavailable"))?;
            let task = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                search_request(&policy, &path, &needle, workspace.as_deref(), worker_cancel)
            });

            let result = match timeout(SEARCH_TIME, task).await {
                Ok(result) => result.map_err(|error| denied(format!("Search failed: {error}")))?,

                Err(_) => {
                    cancel.store(true, Ordering::Relaxed);
                    return Err(denied("Search exceeded the hard time limit"));
                }
            };

            let hits = result?;
            json!({"hits": hits})
        }

        "web_fetch" => {
            let url = params["url"].as_str().ok_or_else(|| denied("fetch.url is required"))?;
            fetch_url(url).await?
        }

        "file_patch" => {
            policy.shell(params["approve"].as_bool() == Some(true))?;

            let reach = placement
                .reach()
                .map_err(|_| denied("Use the sandboxed shell tool for Git-backed patches"))?;

            if params["approve"].as_bool() != Some(true) {
                return Err(denied("Patch approval is required"));
            }

            let text = params["text"].as_str().ok_or_else(|| denied("patch.text is required"))?;
            let workspace = workspace(params["workspace"].as_str())?;
            let root = file_at(policy, ".", workspace.as_deref())?;
            let bound = reach.and_then(|reach| reach.bound(&root, params["reach"].as_str()));
            patch_paths_at(policy, text, workspace.as_deref())?;
            let checked = apply_at(&root, text, true, bound.as_ref())
                .await
                .map_err(|error| denied(format!("Patch check failed: {error}")))?;

            if !checked.status.success() {
                return Err(denied(format!(
                    "Patch check failed: {}",
                    String::from_utf8_lossy(&checked.stderr).trim()
                )));
            }

            let applied = apply_at(&root, text, false, bound.as_ref())
                .await
                .map_err(|error| denied(format!("Patch failed: {error}")))?;

            if !applied.status.success() {
                return Err(denied(format!(
                    "Patch failed: {}",
                    String::from_utf8_lossy(&applied.stderr).trim()
                )));
            }

            json!({"ok": true})
        }

        "git_run" => {
            let approved = params["approve"].as_bool() == Some(true);
            policy.shell(approved)?;

            let reach = placement
                .reach()
                .map_err(|_| denied("Use the sandboxed shell tool for Git operations"))?;

            if !approved {
                return Err(denied("Git execution approval is required"));
            }

            let mut args = params["args"]
                .as_array()
                .ok_or_else(|| denied("git.args is required"))?
                .iter()
                .map(|value| value.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| denied("git.args must contain strings"))?;
            let workspace = workspace(params["workspace"].as_str())?;
            let changes = matches!(args.as_slice(), [command, action, _] if command == "worktree" && action == "add")
                || matches!(args.as_slice(), [command, action, _] if command == "worktree" && action == "remove");

            if changes {
                if params["approve"].as_bool() != Some(true) {
                    return Err(denied("Worktree approval is required"));
                }

                let path = file_at(policy, &args[2], workspace.as_deref())?;

                args[2] = path
                    .to_str()
                    .ok_or_else(|| denied("Worktree path must be valid UTF-8"))?
                    .to_owned();
            } else if !matches!(args.as_slice(), [command] if command == "status" || command == "diff")
                && !matches!(args.as_slice(), [command, list] if command == "worktree" && list == "list")
            {
                return Err(denied("Only git status, diff, and worktree operations are allowed"));
            }

            let root = file_at(policy, ".", workspace.as_deref())?;
            let bound = reach.and_then(|reach| reach.bound(&root, params["reach"].as_str()));
            let output = git_at(&args, &root, bound.as_ref())
                .await
                .map_err(|error| denied(format!("Git failed: {error}")))?;
            command_output(&output)
        }

        "shell_run" => {
            policy.shell(params["approve"].as_bool() == Some(true))?;
            let command =
                params["command"].as_str().ok_or_else(|| denied("shell.command is required"))?;
            let workspace = workspace(params["workspace"].as_str())?;
            let root = file_at(policy, ".", workspace.as_deref())?;
            let elevate = params["elevate"].as_bool() == Some(true);

            let limit = params[krabb_core::limits::SHELL_SECONDS]
                .as_u64()
                .map_or(COMMAND_LIMIT, Duration::from_secs);

            let reach = params["reach"].as_str();

            let output = shell_with(command, &root, placement, elevate, reach, limit)
                .await
                .map_err(|error| denied(format!("Shell failed: {error}")))?;

            let mut value = command_output(&output);

            if elevate && refused_password(&output) {
                value["note"] = json!(sudo_note(command));
            }

            value
        }

        _ => return Ok(None),
    };

    response(id, result)
}

fn tool_specs(shell_enabled: bool) -> Vec<ToolSpec> {
    let mut definitions = vec![
        ("file_read", "Read a text file.", &["path"][..]),
        (
            "file_write",
            "Write a text file with approval. Paths must remain inside the active workspace; use workspace-relative paths.",
            &["path", "text"][..],
        ),
        ("file_list", "List workspace entries.", &["path"][..]),
        ("file_search", "Search workspace text.", &["path", "text"][..]),
        ("web_fetch", "Fetch bounded text from a public HTTPS URL.", &["url"][..]),
        ("file_patch", "Apply an approved Git patch.", &["text"][..]),
        (
            "git_run",
            "Run approved Git operations; repository filters may execute programs.",
            &["args"][..],
        ),
    ];

    definitions.retain(|(name, _, _)| shell_enabled || !matches!(*name, "git_run" | "file_patch"));

    if shell_enabled {
        definitions.push((
            "shell_run",
            "Run an approved local shell command; it may inspect available paths beyond the workspace.",
            &["command"][..],
        ));
    }

    definitions
        .into_iter()
        .map(|(name, description, required)| {
            let properties = required
                .iter()
                .map(|key| {
                    let value = match *key {
                        "args" => serde_json::json!({"type": "array", "items": {"type": "string"}}),
                        _ => serde_json::json!({"type": "string"}),
                    };

                    ((*key).to_owned(), value)
                })
                .collect::<serde_json::Map<_, _>>();

            ToolSpec {
                name: name.into(),
                description: Some(description.into()),
                schema: serde_json::json!({
                    "type": "object",
                    "properties": properties,
                    "required": required,
                    "additionalProperties": false,
                }),
            }
        })
        .collect()
}

fn command_output(output: &std::process::Output) -> serde_json::Value {
    let mut stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let mut truncated = false;

    loop {
        let value = json!({
            "status": output.status.code(),
            "stdout": stdout,
            "stderr": stderr,
            "truncated": truncated
        });

        if serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len()) <= RESULT_LIMIT {
            return value;
        }

        truncated = true;
        halve(&mut stdout);
        halve(&mut stderr);
    }
}

fn halve(text: &mut String) {
    let mut end = text.len() / 2;

    while !text.is_char_boundary(end) {
        end -= 1;
    }

    text.truncate(end);
}

fn response(id: u64, result: serde_json::Value) -> krabb_core::Result<Option<Response>> {
    let response = Response::ok(id, result);

    if serde_json::to_vec(&response)?.len().saturating_add(1) > krabb_core::jsonl::MAX {
        return Err(denied("Tool response exceeds the protocol frame limit"));
    }

    Ok(Some(response))
}

fn denied(error: impl Into<String>) -> krabb_core::Error {
    let error = error.into();
    let message = if error.ends_with('.') { error } else { format!("{error}.") };

    krabb_core::Error::Denied(message)
}

#[cfg(test)]
// Some fixtures here serve only Unix tests.
#[cfg_attr(not(unix), allow(unused_imports, dead_code))]
mod tests;

#[cfg(test)]
mod isolation;
