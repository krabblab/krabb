#![forbid(unsafe_code)]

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

const COMMAND_LIMIT: Duration = Duration::from_secs(120);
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

            let output = shell_with(command, &root, placement, elevate, params["reach"].as_str())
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

#[cfg(test)]
async fn shell(command: &str, root: &Path) -> std::io::Result<std::process::Output> {
    shell_with(command, root, Placement::Host, false, None).await
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Sandbox {
    runtime: String,
    image: String,
}

impl Sandbox {
    fn from_env() -> std::io::Result<Option<Self>> {
        let runtime = std::env::var("KRABB_SANDBOX_RUNTIME").ok();
        let image = std::env::var("KRABB_SANDBOX_IMAGE").ok();

        Self::parse(runtime.as_deref(), image.as_deref())
    }

    fn parse(runtime: Option<&str>, image: Option<&str>) -> std::io::Result<Option<Self>> {
        let Some(runtime) = runtime else {
            if image.is_some() {
                return Err(invalid("KRABB_SANDBOX_IMAGE requires KRABB_SANDBOX_RUNTIME."));
            }

            return Ok(None);
        };

        if runtime == "off" {
            if image.is_some() {
                return Err(invalid("KRABB_SANDBOX_IMAGE cannot be set when sandboxing is off."));
            }

            return Ok(None);
        }

        if !matches!(runtime, "docker" | "podman") {
            return Err(invalid("KRABB_SANDBOX_RUNTIME must be docker, podman, or off."));
        }

        let image = image
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 255
                    && !value.starts_with('-')
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"./:@_-".contains(&byte))
            })
            .ok_or_else(|| invalid("KRABB_SANDBOX_IMAGE must name a valid local image."))?;

        Ok(Some(Self { runtime: runtime.into(), image: image.into() }))
    }

    fn process(&self, command: &str, root: &Path, cidfile: &Path) -> std::io::Result<Command> {
        let root = root
            .to_str()
            .filter(|path| !path.contains(',') && !path.chars().any(char::is_control))
            .ok_or_else(|| invalid("Sandbox workspace path cannot be represented safely."))?;

        let mut process = Command::new(&self.runtime);

        process.arg("create");

        #[cfg(unix)]
        process.arg("--user").arg(format!(
            "{}:{}",
            rustix::process::getuid().as_raw(),
            rustix::process::getgid().as_raw()
        ));

        process
            .args([
                "--pull=never",
                "--read-only",
                "--network=none",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit=128",
                "--memory=1g",
                "--cpus=2",
                "--tmpfs=/tmp:rw,noexec,nosuid,size=64m",
                "--entrypoint=sh",
                "--mount",
            ])
            .arg(format!("type=bind,source={root},target=/workspace"));

        for name in [".git", ".krabb"] {
            let protected = Path::new(root).join(name);

            if std::fs::symlink_metadata(&protected).is_ok_and(|metadata| !metadata.is_symlink()) {
                process.arg("--mount").arg(format!(
                    "type=bind,source={},target=/workspace/{name},readonly",
                    protected.display()
                ));
            }
        }

        process
            .arg("--cidfile")
            .arg(cidfile)
            .args(["--workdir", "/workspace"])
            .arg(&self.image)
            .args(["-lc", command])
            .current_dir(root);

        Ok(process)
    }

    async fn remove(&self, cidfile: &Path) -> std::io::Result<()> {
        let id = match std::fs::read_to_string(cidfile) {
            Ok(id) => id.trim().to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };

        if !(12..=128).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid("Container runtime returned an invalid container ID."));
        }

        let mut process = Command::new(&self.runtime);

        process
            .args(["rm", "--force", &id])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);

        let status = timeout(Duration::from_secs(10), process.status()).await.map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Container cleanup exceeded the time limit.",
            )
        })??;

        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other("Container runtime could not stop the timed-out command."))
        }
    }
}

/// The OS sandbox on this machine and the paths it keeps out of reach below any folder a call
/// is granted.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Reach {
    hidden: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl Reach {
    /// The sandbox, when this machine has one and the host started the plugin, hiding what the
    /// host listed in `KRABB_HIDDEN` or, without that list, every folder of Krabb's home. A list
    /// that does not parse stops the plugin rather than hiding less.
    fn from_env() -> krabb_core::Result<Option<Self>> {
        if krabb_process::Mechanism::current().is_none() {
            return Ok(None);
        }

        let hidden = match std::env::var("KRABB_HIDDEN") {
            Ok(value) => serde_json::from_str::<Vec<PathBuf>>(&value)
                .map_err(|_| denied("KRABB_HIDDEN is not a list of paths"))?,

            Err(_) if state_homes().is_empty() => return Ok(None),
            Err(_) => state_homes().to_vec(),
        };

        let home = std::env::var_os("KRABB_USER_HOME").map(PathBuf::from);

        Ok(Some(Self { hidden, home }))
    }

    /// The bounds of a call that starts in ROOT at the host-owned LEVEL; `host`, which the host
    /// sets only for `system` files with full admin rights, runs unconfined.
    fn bound(&self, root: &Path, level: Option<&str>) -> Option<Bound<'_>> {
        krabb_process::roots(level, root, self.home.as_deref())
            .map(|roots| Bound { reach: self, roots })
    }
}

/// The folders one call's confined commands reach, the first being where they start.
#[derive(Debug)]
struct Bound<'a> {
    reach: &'a Reach,
    roots: Vec<PathBuf>,
}

impl Bound<'_> {
    fn command(
        bound: Option<&Self>,
        program: &str,
    ) -> std::io::Result<(Command, Option<krabb_process::Confinement>)> {
        let Some(bound) = bound else {
            #[cfg(target_os = "macos")]
            return Ok((Command::from(krabb_process::unprivileged(program)), None));

            #[cfg(not(target_os = "macos"))]
            return Ok((Command::new(program), None));
        };

        let confinement = krabb_process::Confinement::new(&bound.roots, &bound.reach.hidden)?;

        let command = Command::from(confinement.command(program));

        Ok((command, Some(confinement)))
    }
}

/// Where shell commands run: a container, then an OS sandbox, then the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Placement<'a> {
    Container(&'a Sandbox),
    Sandbox(&'a Reach),
    Host,
}

impl<'a> Placement<'a> {
    /// The OS sandbox for host-run Git, or an error inside a container.
    fn reach(self) -> Result<Option<&'a Reach>, &'a Sandbox> {
        match self {
            Self::Container(sandbox) => Err(sandbox),
            Self::Sandbox(reach) => Ok(Some(reach)),
            Self::Host => Ok(None),
        }
    }
}

fn placement<'a>(sandbox: Option<&'a Sandbox>, reach: Option<&'a Reach>) -> Placement<'a> {
    if let Some(sandbox) = sandbox {
        return Placement::Container(sandbox);
    }

    if let Some(reach) = reach {
        return Placement::Sandbox(reach);
    }

    Placement::Host
}

/// Runs COMMAND in the shell. Only the host sets ELEVATE, after an approval or an exact
/// Always allow rule for an admin command within the role's admin level; such a command may
/// gain privileges through sudo, and everything else stays unable to.
async fn shell_with(
    command: &str,
    root: &Path,
    placement: Placement<'_>,
    elevate: bool,
    level: Option<&str>,
) -> std::io::Result<std::process::Output> {
    match placement {
        Placement::Container(sandbox) => sandbox_shell(command, root, sandbox).await,

        Placement::Sandbox(reach) if !elevate => {
            host_shell(command, root, reach.bound(root, level).as_ref(), false).await
        }

        // An OS sandbox forbids gaining privileges, so an approved admin command, already
        // capped by the role's admin level, runs outside it or sudo could never work.
        Placement::Sandbox(_) | Placement::Host => host_shell(command, root, None, elevate).await,
    }
}

async fn host_shell(
    command: &str,
    root: &Path,
    bound: Option<&Bound<'_>>,
    elevate: bool,
) -> std::io::Result<std::process::Output> {
    // Windows has no sudo rule, so the admin task runs the command as SYSTEM.
    #[cfg(windows)]
    if elevate {
        let mut process = Command::new(std::env::current_exe()?);

        process.arg(krabb_process::elevation::REQUEST).current_dir(root);

        return Box::pin(contained(process, Some(command.as_bytes()))).await;
    }

    #[cfg(windows)]
    let (mut process, _confinement) = {
        let (process, confinement) = Bound::command(bound, "cmd")?;
        (windows_shell(process, command), confinement)
    };

    // An approved admin command must be able to start sudo, which an unconfined command on macOS
    // cannot.
    #[cfg(not(windows))]
    let (mut process, _confinement) = {
        let (mut process, confinement) = match elevate {
            true => (Command::new("sh"), None),
            false => Bound::command(bound, "sh")?,
        };

        process.args(["-c", command]);
        (process, confinement)
    };

    #[cfg(windows)]
    process.current_dir(shell_directory(root));

    // An inherited PWD names another directory, so the shell would ask getcwd, which the
    // macOS sandbox refuses because it hides the workspace's parents.
    #[cfg(not(windows))]
    process.current_dir(root).env("PWD", root);

    #[cfg(target_os = "linux")]
    if elevate {
        return elevated(process, None).await;
    }

    // macOS runs an approved admin command through root's helper, which checks that this
    // plugin asks and that its level covers the command.
    #[cfg(target_os = "macos")]
    if elevate {
        let mut helper = Command::new("/usr/bin/sudo");

        helper.args(["-n", krabb_process::caller::HELPER, krabb_process::caller::SUDO]);
        helper.current_dir(root);

        return elevated(helper, Some(command.as_bytes())).await;
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = elevate;

    Box::pin(contained(process, None)).await
}

/// Runs an approved admin command without the no-new-privileges lock or the macOS sudo guard.
/// Its own session has no terminal and stdin is empty, so sudo fails at once instead of waiting
/// for a password, and the session's process group still lets a timeout stop the whole command.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn elevated(
    mut command: Command,
    input: Option<&[u8]>,
) -> std::io::Result<std::process::Output> {
    command.env_remove("SUDO_ASKPASS");
    krabb_process::isolate_session(command.as_std_mut());

    capture(command, input, Group::Session).await
}

/// Whether sudo refused because it would have needed a password.
fn refused_password(output: &std::process::Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);

    !output.status.success()
        && stderr.contains("sudo")
        && (stderr.contains("password") || stderr.contains("terminal is required"))
}

fn sudo_note(command: &str) -> String {
    format!(
        "sudo has no rule that lets Krabb run this without a password, so it did not run. Tell \
         the owner to run it themselves: `{command}`. To let Krabb run such commands after \
         approval, the owner can add the rule with `krabb init preset`."
    )
}

/// cmd refuses a `\\?\` verbatim path as its current directory, as it does a UNC path, and
/// starts in the Windows directory instead, so a drive path drops the prefix.
#[cfg(any(windows, test))]
fn shell_directory(root: &Path) -> PathBuf {
    let drive = root
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));

    drive.map_or_else(|| root.to_owned(), PathBuf::from)
}

#[cfg(any(windows, test))]
fn windows_shell(mut process: Command, command: &str) -> Command {
    // cmd never undoes the quoting Rust adds around an argument, so the script goes as written.
    #[cfg(windows)]
    process.raw_arg(krabb_process::cmd_arguments(command));

    #[cfg(not(windows))]
    process.args(["/C", command]);

    process.env("NoDefaultCurrentDirectoryInExePath", "1");
    process
}

#[cfg(test)]
mod windows_shell_environment {
    #[test]
    fn cmd_never_runs_programs_from_the_workspace_directory() {
        let process = super::windows_shell(tokio::process::Command::new("cmd"), "findstr x");

        let found = process.as_std().get_envs().any(|(name, value)| {
            name == "NoDefaultCurrentDirectoryInExePath" && value == Some("1".as_ref())
        });

        assert!(found);
        assert_eq!(process.as_std().get_program(), "cmd");
    }

    #[test]
    fn cmd_starts_in_a_drive_path_without_the_verbatim_prefix() {
        use std::path::Path;

        let directory = |path: &str| super::shell_directory(Path::new(path));

        assert_eq!(directory(r"\\?\C:\work"), Path::new(r"C:\work"));
        assert_eq!(directory(r"\\?\UNC\server\share"), Path::new(r"\\?\UNC\server\share"));
        assert_eq!(directory("/tmp/work"), Path::new("/tmp/work"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cmd_receives_quoted_words_unchanged() {
        let line = r#"echo "a & b" "c\d""#;

        let output =
            super::windows_shell(tokio::process::Command::new("cmd"), line).output().await.unwrap();

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), r#""a & b" "c\d""#);
    }
}

async fn sandbox_shell(
    command: &str,
    root: &Path,
    sandbox: &Sandbox,
) -> std::io::Result<std::process::Output> {
    let cid_dir = cid_dir()?;

    let cidfile = cid_dir.join("id");

    let process = match sandbox.process(command, root, &cidfile) {
        Ok(process) => process,

        Err(error) => {
            let _ = std::fs::remove_dir_all(&cid_dir);
            return Err(error);
        }
    };

    // Creation cannot execute workspace code. The ID is recorded before start, so
    // the host can remove a running container after terminating this plugin.
    let result = async {
        let created = capture(process, None, Group::Own).await?;

        if !created.status.success() {
            return Ok(created);
        }

        let id = std::fs::read_to_string(&cidfile)?;
        let id = id.trim();

        if !(12..=128).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid("Container runtime returned an invalid container ID."));
        }

        let mut start = Command::new(&sandbox.runtime);
        start.args(["start", "--attach", id]).current_dir(root);
        capture(start, None, Group::Own).await
    }
    .await;

    let cleanup = sandbox.remove(&cidfile).await;
    let remove_dir = if cleanup.is_ok() { std::fs::remove_dir_all(&cid_dir) } else { Ok(()) };

    match (result, cleanup, remove_dir) {
        (Ok(output), Ok(()), Ok(())) => Ok(output),
        (Err(error), Ok(()), Ok(())) => Err(error),

        (result, cleanup, remove_dir) => {
            let message = [
                result.err().map(|error| error.to_string()),
                cleanup.err().map(|error| format!("container cleanup failed: {error}")),
                remove_dir.err().map(|error| format!("temporary cleanup failed: {error}")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; ");

            Err(std::io::Error::other(message))
        }
    }
}

fn cid_dir() -> std::io::Result<std::path::PathBuf> {
    let parent = std::env::var_os("KRABB_SANDBOX_TRACKING")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    for _ in 0..16 {
        let nonce = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("krabb-container-{}-{nonce}", std::process::id()));

        match std::fs::create_dir(&path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
                }

                return Ok(path);
            }

            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "Could not allocate a private container ID file.",
    ))
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message)
}

#[cfg(windows)]
const DISABLED_HOOKS: &str = "NUL";

#[cfg(not(windows))]
const DISABLED_HOOKS: &str = "/dev/null";

fn git_command(
    args: &[String],
    bound: Option<&Bound<'_>>,
) -> std::io::Result<(Command, Option<krabb_process::Confinement>)> {
    let (mut process, confinement) = Bound::command(bound, "git")?;

    process.args(["--no-pager", "--no-optional-locks", "-c"]);
    process.arg(format!("core.hooksPath={DISABLED_HOOKS}"));
    process.args(["-c", "core.fsmonitor=false", "-c", "diff.external="]);

    if args.first().is_some_and(|argument| argument == "diff") {
        process.arg("diff").args(["--no-ext-diff", "--no-textconv"]).args(&args[1..]);
    } else {
        process.args(args);
    }

    process.env("GIT_CONFIG_NOSYSTEM", "1");
    process.env("GIT_CONFIG_COUNT", "0");
    process.env_remove("GIT_DIR");
    process.env_remove("GIT_WORK_TREE");
    process.env_remove("GIT_INDEX_FILE");
    process.env_remove("GIT_COMMON_DIR");
    process.env_remove("GIT_OBJECT_DIRECTORY");
    process.env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES");
    process.env_remove("GIT_EXTERNAL_DIFF");
    process.env_remove("GIT_DIFF_OPTS");
    process.env_remove("GIT_PAGER");
    process.env_remove("GIT_SSH");
    process.env_remove("GIT_SSH_COMMAND");
    process.env_remove("GIT_EDITOR");
    process.env_remove("GIT_SEQUENCE_EDITOR");
    process.env_remove("GIT_ASKPASS");
    Ok((process, confinement))
}

#[cfg(test)]
async fn git(args: &[String], root: &Path) -> std::io::Result<std::process::Output> {
    git_at(args, root, None).await
}

async fn git_at(
    args: &[String],
    root: &Path,
    bound: Option<&Bound<'_>>,
) -> std::io::Result<std::process::Output> {
    let (mut process, _confinement) = git_command(args, bound)?;

    process.current_dir(root);
    contained(process, None).await
}

#[cfg(test)]
async fn apply(root: &Path, text: &str, check: bool) -> std::io::Result<std::process::Output> {
    apply_at(root, text, check, None).await
}

async fn apply_at(
    root: &Path,
    text: &str,
    check: bool,
    bound: Option<&Bound<'_>>,
) -> std::io::Result<std::process::Output> {
    let (mut command, _confinement) = git_command(&["apply".into()], bound)?;

    // Named, so Git never guesses another depth than the one the path check assumes.
    command.args(["--whitespace=error", "-p1"]);

    if check {
        command.arg("--check");
    }

    command
        .arg("-")
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    contained(command, Some(text.as_bytes())).await
}

async fn contained(
    command: Command,
    input: Option<&[u8]>,
) -> std::io::Result<std::process::Output> {
    #[cfg(target_os = "linux")]
    let command = {
        let mut command = command;
        krabb_process::restrict_process_group(command.as_std_mut());
        command
    };

    #[cfg(any(unix, windows))]
    {
        capture(command, input, Group::Own).await
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (command, input);

        Err(std::io::Error::new(
            ErrorKind::Unsupported,
            "Host command containment is unavailable on this platform.",
        ))
    }
}

/// Which processes a timeout or cancellation stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// Only the child.
    Child,
    /// The child's own new process group, with every descendant in it.
    Own,
    /// The process group of a child that starts its own session itself before it runs, which
    /// makes it the group's leader already.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos")),
        allow(dead_code, reason = "only Linux and macOS elevate through sudo")
    )]
    Session,
}

async fn capture(
    mut command: Command,
    input: Option<&[u8]>,
    group: Group,
) -> std::io::Result<std::process::Output> {
    let stops_group = group != Group::Child;

    let patience = if group == Group::Session { ELEVATED_GRACE } else { CLEANUP };

    command
        .stdin(if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    #[cfg(windows)]
    let job = stops_group.then(krabb_process::TerminalJob::new).transpose()?;

    #[cfg(windows)]
    if stops_group {
        command.creation_flags(krabb_process::CREATE_SUSPENDED);
    }

    #[cfg(unix)]
    if group == Group::Own {
        command.process_group(0);
    }

    command.kill_on_drop(true);

    let mut child = spawn(&mut command).await?;
    let process_id = child.id();

    #[cfg(windows)]
    if let Some(job) = &job {
        let process_id = process_id.ok_or_else(|| invalid("Process has no ID."))?;

        if let Err(error) = job.assign_and_resume(process_id) {
            job.terminate();

            let _ = child.kill().await;
            let _ = child.wait().await;

            return Err(error);
        }
    }

    let process_group = process_id.filter(|_| stops_group);

    if let Some(input) = input {
        let mut pipe = child.stdin.take().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stdin.")
        })?;

        pipe.write_all(input).await?;
        pipe.shutdown().await?;
    }

    let stdout = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stdout.")
    })?;

    let stderr = child.stderr.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stderr.")
    })?;

    let result = timeout(COMMAND_LIMIT, async {
        let stdout = limited(stdout);
        let stderr = limited(stderr);
        tokio::pin!(stdout, stderr);
        let status = child.wait();

        tokio::pin!(status);

        tokio::select! {
            status = &mut status => {
                let status = status?;

                #[cfg(windows)]
                if let Some(job) = &job {
                    job.terminate();
                }

                let (stdout, stderr) = tokio::try_join!(stdout, stderr)?;

                Ok(std::process::Output { status, stdout, stderr })
            }

            stdout = &mut stdout => {
                let stdout = stdout?;
                let (status, stderr) = tokio::select! {
                    status = &mut status => {
                        let status = status?;

                        #[cfg(windows)]
                        if let Some(job) = &job {
                            job.terminate();
                        }

                        (status, stderr.await?)
                    }

                    stderr = &mut stderr => {
                        let stderr = stderr?;
                        let status = status.await?;

                        #[cfg(windows)]
                        if let Some(job) = &job {
                            job.terminate();
                        }

                        (status, stderr)
                    }
                };

                Ok(std::process::Output { status, stdout, stderr })
            }

            stderr = &mut stderr => {
                let stderr = stderr?;
                let (status, stdout) = tokio::select! {
                    status = &mut status => {
                        let status = status?;

                        #[cfg(windows)]
                        if let Some(job) = &job {
                            job.terminate();
                        }

                        (status, stdout.await?)
                    }

                    stdout = &mut stdout => {
                        let stdout = stdout?;
                        let status = status.await?;

                        #[cfg(windows)]
                        if let Some(job) = &job {
                            job.terminate();
                        }

                        (status, stdout)
                    }
                };

                Ok(std::process::Output { status, stdout, stderr })
            }
        }
    })
    .await;

    #[cfg(windows)]
    if let Some(job) = &job {
        job.terminate();
    }

    match result {
        Ok(Ok(output)) => {
            if stops_group {
                stop(&mut child, process_group, true, CLEANUP).await;
            }

            Ok(output)
        }

        Ok(Err(error)) => {
            stop(&mut child, process_group, stops_group, patience).await;
            Err(error)
        }

        Err(_) => {
            stop(&mut child, process_group, stops_group, patience).await;

            let message = match group {
                Group::Session => {
                    "Process exceeded the execution time limit. It ran with admin rights, which \
                     Krabb cannot always stop, so check whether it is still running before \
                     running it again."
                }

                Group::Child | Group::Own => "Process exceeded the execution time limit.",
            };

            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, message))
        }
    }
}

async fn spawn(command: &mut Command) -> std::io::Result<tokio::process::Child> {
    const ATTEMPTS: usize = 5;

    for attempt in 0..ATTEMPTS {
        match command.spawn() {
            Err(error) if krabb_process::busy(&error) && attempt + 1 < ATTEMPTS => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            result => return result,
        }
    }

    unreachable!("the bounded spawn loop always returns a result")
}

async fn limited<R: AsyncRead + Unpin>(mut input: R) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();

    let mut buffer = [0_u8; 16 * 1024];

    loop {
        let count = input.read(&mut buffer).await?;

        if count == 0 {
            return Ok(bytes);
        }

        if count > OUTPUT_LIMIT.saturating_sub(bytes.len()) {
            return Err(std::io::Error::new(
                ErrorKind::FileTooLarge,
                "Process output exceeds the size limit.",
            ));
        }

        bytes.extend_from_slice(&buffer[..count]);
    }
}

/// How long a finished command's leftover processes get between TERM and KILL.
const CLEANUP: Duration = Duration::from_millis(100);

/// An interrupted elevated command's root processes ignore Krabb's KILL, but sudo passes TERM
/// on to them, so they get longer to stop on their own.
const ELEVATED_GRACE: Duration = Duration::from_secs(5);

/// Stops CHILD and, with GROUP, its process group: TERM, then KILL after GRACE.
async fn stop(child: &mut Child, process_id: Option<u32>, group: bool, grace: Duration) {
    #[cfg(unix)]
    if group && let Some(group) = process_id.and_then(external_group) {
        let _ = kill_process_group(group, Signal::TERM);

        tokio::time::sleep(grace).await;
        kill_group(group, Signal::KILL);
    }

    #[cfg(windows)]
    let _ = (process_id, group, grace);

    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(unix)]
fn external_group(id: u32) -> Option<Pid> {
    let group = Pid::from_raw(i32::try_from(id).ok()?)?;

    (group != getpgrp()).then_some(group)
}

#[cfg(unix)]
fn kill_group(group: Pid, signal: Signal) {
    if group == getpgrp() {
        return;
    }

    let _ = kill_process_group(group, signal);

    let Ok(output) = std::process::Command::new("ps").args(["-eo", "pid=,pgid="]).output() else {
        return;
    };

    let current = std::process::id();

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();

        let Some(pid) =
            fields.next().and_then(|value| value.parse::<i32>().ok()).and_then(Pid::from_raw)
        else {
            continue;
        };

        let Some(pgid) =
            fields.next().and_then(|value| value.parse::<i32>().ok()).and_then(Pid::from_raw)
        else {
            continue;
        };

        if pgid == group && pid.as_raw_pid() as u32 != current {
            let _ = kill_process(pid, signal);
        }
    }
}

async fn fetch_url(value: &str) -> krabb_core::Result<serde_json::Value> {
    let permit = timeout(FETCH_TIME, fetches().acquire_owned())
        .await
        .map_err(|_| denied("Web fetch exceeded the hard time limit"))?
        .map_err(|_| denied("Web fetch is unavailable"))?;

    timeout(FETCH_TIME, async move {
        let _permit = permit;
        fetch_url_bounded(value).await
    })
    .await
    .map_err(|_| denied("Web fetch exceeded the hard time limit"))?
}

fn fetches() -> Arc<Semaphore> {
    Arc::clone(FETCHES.get_or_init(|| Arc::new(Semaphore::new(4))))
}

async fn fetch_url_bounded(value: &str) -> krabb_core::Result<serde_json::Value> {
    let mut url = fetch_url_parse(value)?;

    for redirect in 0..=FETCH_REDIRECT_LIMIT {
        let host =
            url.host_str().ok_or_else(|| denied("Web fetch URL must include a public host"))?;

        let port = url
            .port_or_known_default()
            .ok_or_else(|| denied("Web fetch URL has no supported port"))?;

        if port != 443 {
            return Err(denied("Web fetch only supports HTTPS on port 443"));
        }

        let lookup = timeout(FETCH_CONNECT_TIME, lookup_host((host, port)))
            .await
            .map_err(|_| denied("Web fetch host lookup timed out"))?
            .map_err(|_| denied("Web fetch host lookup failed"))?;

        let addresses = lookup.collect::<Vec<_>>();

        if addresses.is_empty() || addresses.iter().any(|address| !public_ip(address.ip())) {
            return Err(denied("Web fetch may only connect to public IP addresses"));
        }

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(FETCH_CONNECT_TIME)
            .timeout(FETCH_TIME)
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|_| denied("Web fetch client could not be configured"))?;

        let mut response = client
            .get(url.clone())
            .header(ACCEPT, "text/html, text/plain, application/json, */*;q=0.5")
            .send()
            .await
            .map_err(|_| denied("Web fetch request failed"))?;

        let status = response.status();

        if status.is_redirection() {
            if redirect == FETCH_REDIRECT_LIMIT {
                return Err(denied("Web fetch exceeded the redirect limit"));
            }

            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| denied("Web fetch redirect did not include a valid location"))?;

            let next =
                url.join(location).map_err(|_| denied("Web fetch redirect URL is invalid"))?;

            url = fetch_url_parse(next.as_str())?;

            continue;
        }

        if response.content_length().is_some_and(|length| length > FETCH_BODY_LIMIT as u64) {
            return Err(denied("Web fetch response exceeded the body limit"));
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("unknown")
            .chars()
            .take(256)
            .collect::<String>();

        let mut body = Vec::new();

        while let Some(chunk) =
            response.chunk().await.map_err(|_| denied("Web fetch response could not be read"))?
        {
            if body.len().saturating_add(chunk.len()) > FETCH_BODY_LIMIT {
                return Err(denied("Web fetch response exceeded the body limit"));
            }

            body.extend_from_slice(&chunk);
        }

        let mut text = String::from_utf8_lossy(&body).into_owned();

        let truncated = text.len() > FETCH_TEXT_LIMIT;

        if truncated {
            let mut end = FETCH_TEXT_LIMIT;

            while !text.is_char_boundary(end) {
                end -= 1;
            }

            text.truncate(end);
        }

        return Ok(json!({
            "status": status.as_u16(),
            "content_type": content_type,
            "text": text,
            "truncated": truncated,
        }));
    }

    Err(denied("Web fetch exceeded the redirect limit"))
}

fn fetch_url_parse(value: &str) -> krabb_core::Result<Url> {
    if value.len() > 8 * 1024 {
        return Err(denied("Web fetch URL exceeded the length limit"));
    }

    let url = Url::parse(value).map_err(|_| denied("Web fetch URL is invalid"))?;

    if url.scheme() != "https" || url.username() != "" || url.password().is_some() {
        return Err(denied("Web fetch requires an HTTPS URL without credentials"));
    }

    if url.port().is_some_and(|port| port != 443) {
        return Err(denied("Web fetch only supports HTTPS on port 443"));
    }

    let host = url.host_str().ok_or_else(|| denied("Web fetch URL must include a public host"))?;
    let host = host.to_ascii_lowercase();

    if host == "localhost"
        || [".localhost", ".local", ".internal", ".test", ".invalid", ".example"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
    {
        return Err(denied("Web fetch may not access local hostnames"));
    }

    Ok(url)
}

fn public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => public_ipv4(address),
        IpAddr::V6(address) => public_ipv6(address),
    }
}

fn public_ipv4(address: Ipv4Addr) -> bool {
    let value = u32::from(address);

    let in_range = |network: Ipv4Addr, prefix: u32| {
        let mask = u32::MAX << (32 - prefix);
        value & mask == u32::from(network) & mask
    };

    !(address.is_unspecified()
        || address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || in_range(Ipv4Addr::new(0, 0, 0, 0), 8)
        || in_range(Ipv4Addr::new(100, 64, 0, 0), 10)
        || in_range(Ipv4Addr::new(192, 0, 0, 0), 24)
        || in_range(Ipv4Addr::new(192, 0, 2, 0), 24)
        || in_range(Ipv4Addr::new(192, 88, 99, 0), 24)
        || in_range(Ipv4Addr::new(198, 18, 0, 0), 15)
        || in_range(Ipv4Addr::new(198, 51, 100, 0), 24)
        || in_range(Ipv4Addr::new(203, 0, 113, 0), 24)
        || in_range(Ipv4Addr::new(240, 0, 0, 0), 4))
}

fn public_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    let global_unicast = segments[0] & 0xe000 == 0x2000;
    let documentation = segments[0] == 0x2001 && segments[1] == 0x0db8;
    let teredo = segments[0] == 0x2001 && segments[1] == 0;
    let orchid = segments[0] == 0x2001 && segments[1] & 0xfff0 == 0x0010;
    let six_to_four = segments[0] == 0x2002;

    global_unicast
        && !documentation
        && !teredo
        && !orchid
        && !six_to_four
        && address.to_ipv4_mapped().is_none()
}

fn denied(error: impl Into<String>) -> krabb_core::Error {
    let error = error.into();
    let message = if error.ends_with('.') { error } else { format!("{error}.") };

    krabb_core::Error::Denied(message)
}

#[cfg(test)]
fn file(policy: &Policy, path: &str) -> krabb_core::Result<PathBuf> {
    file_at(policy, path, None)
}

fn workspace(path: Option<&str>) -> krabb_core::Result<Option<PathBuf>> {
    let Some(path) = path.filter(|path| !path.trim().is_empty()) else {
        return Ok(None);
    };

    let workspace = std::fs::canonicalize(path)
        .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;

    if !workspace.is_dir() {
        return Err(denied("Workspace is not a directory"));
    }

    Ok(Some(workspace))
}

fn file_at(policy: &Policy, path: &str, workspace: Option<&Path>) -> krabb_core::Result<PathBuf> {
    let root =
        workspace.or(policy.root.as_deref()).ok_or_else(|| denied("Workspace root is unset"))?;

    let root = std::fs::canonicalize(root)
        .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;

    if !root.is_dir() {
        return Err(denied("Workspace is not a directory"));
    }

    let candidate =
        if Path::new(path).is_absolute() { PathBuf::from(path) } else { root.join(path) };

    protect(&candidate, &root)?;

    if Path::new(path).components().any(|component| component == Component::ParentDir) {
        return Err(denied("Path traversal is not allowed"));
    }

    match std::fs::symlink_metadata(&candidate) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(denied("Path cannot be a symbolic link"));
        }

        Ok(_) => {}

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(denied(format!("Path is unavailable: {error}"))),
    }

    let clean = if candidate.exists() {
        std::fs::canonicalize(candidate)
            .map_err(|error| denied(format!("Path is unavailable: {error}")))?
    } else {
        let mut parent = candidate.parent().ok_or_else(|| denied("Path has no parent"))?;
        let mut missing = Vec::new();

        while !parent.exists() {
            missing.push(parent.file_name().ok_or_else(|| denied("Path has no name"))?.to_owned());
            parent = parent.parent().ok_or_else(|| denied("Path has no parent"))?;
        }

        let mut clean = std::fs::canonicalize(parent)
            .map_err(|error| denied(format!("Path parent is unavailable: {error}")))?;

        for part in missing.into_iter().rev() {
            clean.push(part);
        }

        clean.push(candidate.file_name().ok_or_else(|| denied("Path has no name"))?);
        clean
    };

    protect(&clean, &root)?;

    if state(&clean, &root, state_homes()) {
        return Err(denied("Krabb state is not a workspace file"));
    }

    if clean.starts_with(&root) { Ok(clean) } else { Err(denied("Path leaves the workspace")) }
}

/// Every folder of the host's home: config and logs may live apart from data, and none of
/// them is a workspace file even when the workspace contains them.
fn state_homes() -> &'static [PathBuf] {
    static HOMES: OnceLock<Vec<PathBuf>> = OnceLock::new();

    HOMES.get_or_init(|| {
        if std::env::var_os("KRABB_HOME").is_none() {
            return Vec::new();
        }

        let layout = krabb_file::Layout::current();

        krabb_file::Kind::ALL
            .iter()
            .map(|kind| {
                let path = layout.path(*kind);

                // A folder made later, such as the cache, is hidden as well.
                std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
            })
            .collect()
    })
}

fn state(path: &Path, root: &Path, homes: &[PathBuf]) -> bool {
    homes.iter().any(|home| path.starts_with(home) && !root.starts_with(home))
}

fn reserved(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".krabb")
}

fn protect(path: &Path, root: &Path) -> krabb_core::Result<()> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Ok(());
    };

    let parts = relative.components().collect::<Vec<_>>();

    for (index, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else {
            continue;
        };

        let name = name.to_string_lossy();
        let name = name.split(':').next().unwrap_or_default().trim_end_matches(['.', ' ']);

        let media = parts.get(index + 1).is_some_and(|part| {
            matches!(part, Component::Normal(name) if name.to_string_lossy().eq_ignore_ascii_case("media"))
        });

        if reserved(name) && !(name.eq_ignore_ascii_case(".krabb") && media) {
            return Err(denied(
                "Runtime state and other conversation storage are not workspace files",
            ));
        }
    }

    Ok(())
}

struct Confined {
    #[cfg(windows)]
    _guards: Vec<std::fs::File>,
    display: PathBuf,
    #[cfg(unix)]
    directory: OwnedFd,
    #[cfg(unix)]
    name: Option<OsString>,
    #[cfg(not(unix))]
    path: PathBuf,
}

#[cfg(unix)]
fn io_error(error: rustix::io::Errno) -> std::io::Error {
    std::io::Error::from_raw_os_error(error.raw_os_error())
}

#[cfg(unix)]
fn components(path: &Path) -> krabb_core::Result<Vec<OsString>> {
    path.components()
        .map(|component| match component {
            Component::Normal(value) => Ok(value.to_owned()),
            Component::CurDir => Ok(OsString::new()),
            _ => Err(denied("Path is not relative to the workspace")),
        })
        .filter(|component| component.as_ref().map_or(true, |value| !value.is_empty()))
        .collect()
}

#[cfg(unix)]
fn open_directory(path: &Path) -> std::io::Result<OwnedFd> {
    openat(
        rustix::fs::CWD,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io_error)
}

#[cfg(unix)]
fn descend(mut directory: OwnedFd, parts: &[OsString], create: bool) -> std::io::Result<OwnedFd> {
    for part in parts {
        if create {
            match rustix::fs::mkdirat(&directory, part, Mode::from_raw_mode(0o700)) {
                Ok(()) => {}

                Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
        }

        directory = openat(
            &directory,
            part,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io_error)?;
    }

    Ok(directory)
}

fn confined(
    policy: &Policy,
    path: &str,
    workspace: Option<&Path>,
    create: bool,
) -> krabb_core::Result<Confined> {
    let display = file_at(policy, path, workspace)?;

    #[cfg(unix)]
    {
        let configured = workspace
            .or(policy.root.as_deref())
            .ok_or_else(|| denied("Workspace root is unset"))?;

        let root = std::fs::canonicalize(configured)
            .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;
        let target =
            display.strip_prefix(&root).map_err(|_| denied("Path leaves the workspace"))?;

        let mut target_parts = components(target)?;
        let name = target_parts.pop();
        let root_fd = open_directory(&root)
            .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;
        let directory = descend(root_fd, &target_parts, create)
            .map_err(|error| denied(format!("Path is unavailable: {error}")))?;

        Ok(Confined { display, directory, name })
    }

    #[cfg(windows)]
    {
        let guards = lock_parents(&display, create)
            .map_err(|error| denied(format!("Path is unavailable: {error}")))?;
        Ok(Confined { path: display.clone(), display, _guards: guards })
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = (display, create);
        Err(denied("Confined filesystem access is unsupported on this platform"))
    }
}

#[cfg(unix)]
impl Confined {
    fn open(&self, flags: OFlags) -> std::io::Result<OwnedFd> {
        match &self.name {
            Some(name) => openat(
                &self.directory,
                name,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io_error),
            None => self.directory.try_clone(),
        }
    }

    fn child(&self, name: OsString) -> std::io::Result<Self> {
        let directory = self.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        Ok(Self { display: self.display.join(&name), directory, name: Some(name) })
    }
}

#[cfg(not(unix))]
impl Confined {
    fn child(&self, name: OsString) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            let path = self.path.join(&name);
            let guards = lock_parents(&path, false)?;
            Ok(Self { display: path.clone(), path, _guards: guards })
        }

        #[cfg(not(windows))]
        {
            let _ = name;
            Err(std::io::Error::other("Confined filesystem access is unsupported"))
        }
    }
}

fn read_confined(path: &Confined) -> std::io::Result<String> {
    #[cfg(unix)]
    let file = std::fs::File::from(path.open(OFlags::RDONLY | OFlags::NONBLOCK)?);

    #[cfg(not(unix))]
    let file = open_confined(&path.path, false)?;

    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "Path is not a regular file."));
    }

    read_text(file)
}

fn write_confined(path: &Confined, value: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let Some(name) = path.name.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Cannot write a workspace directory.",
            ));
        };

        use std::os::unix::fs::PermissionsExt;

        let permissions = match statat(&path.directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => {
                if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "Write destination must be a regular file.",
                    ));
                }

                Some(std::fs::Permissions::from_mode(unix_mode_bits(metadata.st_mode & 0o777)))
            }

            Err(error) if io_error(error).kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(error)),
        };

        for _ in 0..100 {
            let number = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
            let temporary = format!(".krabb-write-{}-{number}", std::process::id());
            let fd = match openat(
                &path.directory,
                &temporary,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(fd) => fd,

                Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => {
                    continue;
                }

                Err(error) => return Err(io_error(error)),
            };

            let mut file = std::fs::File::from(fd);
            let result = (|| {
                file.write_all(value.as_bytes())?;

                if let Some(permissions) = &permissions {
                    file.set_permissions(permissions.clone())?;
                }

                file.sync_all()
            })();

            if let Err(error) = result {
                let _ = unlinkat(&path.directory, &temporary, AtFlags::empty());
                return Err(error);
            }

            if let Err(error) = renameat(&path.directory, &temporary, &path.directory, name) {
                let _ = unlinkat(&path.directory, &temporary, AtFlags::empty());
                return Err(io_error(error));
            }

            return Ok(());
        }

        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "Could not allocate a confined temporary file.",
        ))
    }

    #[cfg(not(unix))]
    {
        let mut file = open_confined(&path.path, true)?;
        file.write_all(value.as_bytes())?;
        file.sync_all()
    }
}

#[cfg(unix)]
fn unix_mode_bits(mode: impl Into<u32>) -> u32 {
    mode.into()
}

#[cfg(windows)]
fn lock_parents(path: &Path, create: bool) -> std::io::Result<Vec<std::fs::File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ,
    };

    let mut guards = Vec::new();
    let parents = path.parent().ok_or_else(|| std::io::Error::other("Path has no parent"))?;

    for parent in parents.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if create && !parent.exists() {
            std::fs::create_dir(parent)?;
        }

        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)?;

        let metadata = file.metadata()?;

        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other("Reparse points are not allowed"));
        }

        guards.push(file);
    }

    Ok(guards)
}

#[cfg(windows)]
fn open_confined(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    use std::fs::OpenOptions;

    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    let mut options = OpenOptions::new();

    options.read(!write).write(write).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);

    if write {
        options.create(true);
    }

    let file = options.open(path)?;

    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other("Reparse points are not allowed"));
    }

    if write {
        file.set_len(0)?;
    }

    Ok(file)
}

#[cfg(all(not(unix), not(windows)))]
fn open_confined(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();

    options.read(!write).write(write);

    if write {
        options.create(true).truncate(true);
    }

    options.open(path)
}

fn list_confined(path: &Confined) -> std::io::Result<Vec<String>> {
    #[cfg(unix)]
    {
        let mut directory =
            Dir::new(path.open(OFlags::RDONLY | OFlags::DIRECTORY)?).map_err(io_error)?;

        let mut names = Vec::new();

        for entry in &mut directory {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().to_string_lossy();

            if name != "." && name != ".." {
                if names.len() >= ENTRY_LIMIT {
                    return Err(std::io::Error::other("List exceeds the entry limit"));
                }

                names.push(name.into_owned());
            }
        }

        Ok(names)
    }

    #[cfg(not(unix))]
    {
        let mut names = Vec::new();

        #[cfg(windows)]
        let _guards = lock_parents(&path.path.join(".krabb-directory-lock"), false)?;

        for entry in std::fs::read_dir(&path.path)? {
            let entry = entry?;

            if names.len() >= ENTRY_LIMIT {
                return Err(std::io::Error::other("List exceeds the entry limit"));
            }

            names.push(entry.file_name().to_string_lossy().into_owned());
        }

        Ok(names)
    }
}

/// The old and new line counts of a hunk header such as `@@ -3,2 +3 @@`, where a missing count
/// is one line.
fn hunk(line: &str) -> Option<(usize, usize)> {
    let mut ranges = line.strip_prefix("@@ -")?.split(' ');

    let count = |range: &str| match range.split_once(',') {
        Some((_, count)) => count.parse().ok(),
        None => range.parse::<usize>().ok().map(|_| 1),
    };

    let old = count(ranges.next()?)?;
    let new = count(ranges.next()?.strip_prefix('+')?)?;

    Some((old, new))
}

/// What a hunk's body still holds after LINE, or none when its counts do not allow LINE, which
/// is then read as a header again.
fn rest(line: &str, (old, new): (usize, usize)) -> Option<(usize, usize)> {
    match line.as_bytes().first() {
        Some(b'-') if old > 0 => Some((old - 1, new)),
        Some(b'+') if new > 0 => Some((old, new - 1)),
        Some(b' ') | None if old > 0 && new > 0 => Some((old - 1, new - 1)),
        Some(b'\\') => Some((old, new)),
        _ => None,
    }
}

/// The patch header lines that name a path as Git will use it, without a leading folder.
const PATCH_MOVES: [&str; 6] =
    ["rename from ", "rename to ", "rename old ", "rename new ", "copy from ", "copy to "];

/// The patch header lines that carry a file's mode.
const PATCH_MODES: [&str; 4] = ["new file mode ", "deleted file mode ", "new mode ", "old mode "];

#[cfg(test)]
fn patch_paths(policy: &Policy, text: &str) -> krabb_core::Result<()> {
    patch_paths_at(policy, text, None)
}

fn patch_paths_at(policy: &Policy, text: &str, workspace: Option<&Path>) -> krabb_core::Result<()> {
    let mut paths = Vec::new();

    // Git reads mode lines only between a `diff --git` line and the first hunk.
    let mut header = false;

    // The old and new lines the current hunk still holds. Its body is content, so a removed
    // `-- comment` there is never read as a `--- ` path.
    let mut body = (0, 0);

    for line in text.lines() {
        if body != (0, 0) {
            if let Some(rest) = rest(line, body) {
                body = rest;
                continue;
            }

            body = (0, 0);
        }

        // A link or submodule entry would point outside the workspace under a name inside it,
        // which later commands would follow unasked. Git keeps only a mode's type bits, so any
        // other spelling could still name a link.
        let mode = PATCH_MODES.iter().find_map(|prefix| line.strip_prefix(prefix));

        if header && mode.is_some_and(|mode| !matches!(mode.trim_end(), "100644" | "100755")) {
            return Err(denied("Patches may only create or change regular files"));
        }

        if line.starts_with("@@") {
            header = false;
            body = hunk(line).unwrap_or_default();
        }

        if let Some(value) = line.strip_prefix("diff --git ") {
            header = true;

            let mut parts = value.split_whitespace();

            if let (Some(from), Some(to)) = (parts.next(), parts.next()) {
                paths.extend([(from, true), (to, true)]);
            }
        } else if let Some(value) = line.strip_prefix("--- ").or_else(|| line.strip_prefix("+++ "))
            && let Some(path) = value.split_whitespace().next()
        {
            paths.push((path, true));
        } else if let Some(value) = PATCH_MOVES.iter().find_map(|prefix| line.strip_prefix(prefix))
            && let Some(path) = value.split_whitespace().next()
        {
            paths.push((path, false));
        }
    }

    if paths.is_empty() {
        return Err(denied("Patch does not declare any file paths"));
    }

    for (path, prefixed) in paths {
        if path == "/dev/null" {
            continue;
        }

        if path.starts_with('"') {
            return Err(denied("Patch file names must be plain, unquoted paths"));
        }

        // Git drops the first folder of a header path whatever it is called, and takes rename
        // and copy paths as written, so the path checked here must be the one Git will use.
        let path = match (prefixed, path.strip_prefix("a/").or_else(|| path.strip_prefix("b/"))) {
            (true, Some(path)) => path,
            (true, None) => return Err(denied("Patch paths must start with a/ or b/")),
            (false, _) => path,
        };

        file_at(policy, path, workspace)?;
    }

    Ok(())
}

#[cfg(test)]
fn search(
    path: &Path,
    policy: &Policy,
    needle: &str,
    hits: &mut Vec<String>,
) -> krabb_core::Result<()> {
    let mut budget = Search::new();

    search_at(path, policy, needle, hits, None, &mut budget, 0)
}

fn searches() -> Arc<Semaphore> {
    Arc::clone(SEARCHES.get_or_init(|| Arc::new(Semaphore::new(1))))
}

struct Search {
    nodes: usize,
    directories: usize,
    files: usize,
    bytes: u64,
    started: Instant,
    cancel: Arc<AtomicBool>,
}

impl Search {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_cancel(Arc::new(AtomicBool::new(false)))
    }

    fn with_cancel(cancel: Arc<AtomicBool>) -> Self {
        Self { nodes: 0, directories: 0, files: 0, bytes: 0, started: Instant::now(), cancel }
    }

    fn check(&self) -> krabb_core::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(denied("Search was cancelled"))
        } else {
            Ok(())
        }
    }

    fn visit(&mut self, depth: usize, directory: bool) -> krabb_core::Result<()> {
        self.check()?;

        if depth > SEARCH_DEPTH {
            return Err(denied("Search exceeds the directory depth limit"));
        }

        if self.started.elapsed() > SEARCH_TIME {
            return Err(denied("Search exceeds the time limit"));
        }

        self.nodes = self.nodes.saturating_add(1);

        if self.nodes > SEARCH_NODES {
            return Err(denied("Search exceeds the entry limit"));
        }

        let count = if directory { &mut self.directories } else { &mut self.files };

        *count = count.saturating_add(1);

        let limit = if directory { SEARCH_DIRECTORIES } else { SEARCH_FILES };

        if *count > limit {
            return Err(denied(if directory {
                "Search exceeds the directory limit"
            } else {
                "Search exceeds the file limit"
            }));
        }

        Ok(())
    }

    fn read(&mut self, size: u64) -> krabb_core::Result<()> {
        self.check()?;
        self.bytes = self.bytes.saturating_add(size);

        if self.bytes > SEARCH_BYTES {
            return Err(denied("Search exceeds the byte limit"));
        }

        Ok(())
    }
}

fn search_at(
    path: &Path,
    policy: &Policy,
    needle: &str,
    hits: &mut Vec<String>,
    workspace: Option<&Path>,
    budget: &mut Search,
    depth: usize,
) -> krabb_core::Result<()> {
    let display = file_at(policy, path.to_string_lossy().as_ref(), workspace)?;

    if !display.exists() {
        return Ok(());
    }

    let path = confined(policy, display.to_string_lossy().as_ref(), workspace, false)?;

    search_confined(&path, needle, hits, budget, depth)
}

fn search_confined(
    path: &Confined,
    needle: &str,
    hits: &mut Vec<String>,
    budget: &mut Search,
    depth: usize,
) -> krabb_core::Result<()> {
    #[cfg(unix)]
    {
        let fd = path
            .open(OFlags::RDONLY | OFlags::NONBLOCK)
            .map_err(|error| denied(format!("Search failed: {error}")))?;

        let metadata = std::fs::File::from(
            fd.try_clone().map_err(|error| denied(format!("Search failed: {error}")))?,
        )
        .metadata()
        .map_err(|error| denied(format!("Search failed: {error}")))?;

        budget.visit(depth, metadata.is_dir())?;

        if metadata.is_dir() {
            let mut directory =
                Dir::new(fd).map_err(|error| denied(format!("Search failed: {error}")))?;

            for entry in &mut directory {
                let entry = entry.map_err(|error| denied(format!("Search failed: {error}")))?;
                let entry_name = entry.file_name().to_string_lossy();

                if matches!(entry_name.as_ref(), "." | "..") || reserved(&entry_name) {
                    continue;
                }

                if entry.file_type().is_symlink() {
                    continue;
                }

                let name = OsString::from(entry_name.as_ref());

                if state_homes().contains(&path.display.join(&name)) {
                    continue;
                }

                let child =
                    path.child(name).map_err(|error| denied(format!("Search failed: {error}")))?;

                search_confined(&child, needle, hits, budget, depth + 1)?;
            }
        } else if metadata.is_file() {
            budget.read(metadata.len())?;

            if let Ok(text) = read_text(std::fs::File::from(fd)) {
                for (line, value) in text.lines().enumerate() {
                    budget.check()?;

                    if value.contains(needle) {
                        if hits.len() >= HIT_LIMIT {
                            return Err(denied("Search exceeds the result limit"));
                        }

                        hits.push(format!("{}:{}", path.display.display(), line + 1));
                    }
                }
            }
        }

        Ok(())
    }

    #[cfg(not(unix))]
    {
        let metadata = std::fs::metadata(&path.path)
            .map_err(|error| denied(format!("Search failed: {error}")))?;

        budget.visit(depth, metadata.is_dir())?;

        if metadata.is_dir() {
            #[cfg(windows)]
            let _guards = lock_parents(&path.path.join(".krabb-directory-lock"), false)
                .map_err(|error| denied(format!("Search failed: {error}")))?;

            for entry in std::fs::read_dir(&path.path)
                .map_err(|error| denied(format!("Search failed: {error}")))?
            {
                let entry = entry.map_err(|error| denied(format!("Search failed: {error}")))?;

                if entry
                    .file_type()
                    .map_err(|error| denied(format!("Search failed: {error}")))?
                    .is_symlink()
                {
                    continue;
                }

                if reserved(&entry.file_name().to_string_lossy())
                    || state_homes().contains(&path.display.join(entry.file_name()))
                {
                    continue;
                }

                let child = path
                    .child(entry.file_name())
                    .map_err(|error| denied(format!("Search failed: {error}")))?;

                search_confined(&child, needle, hits, budget, depth + 1)?;
            }
        } else if metadata.is_file() {
            budget.read(metadata.len())?;

            if let Ok(text) = read_text(
                open_confined(&path.path, false)
                    .map_err(|error| denied(format!("Search failed: {error}")))?,
            ) {
                for (line, value) in text.lines().enumerate() {
                    budget.check()?;

                    if value.contains(needle) {
                        if hits.len() >= HIT_LIMIT {
                            return Err(denied("Search exceeds the result limit"));
                        }

                        hits.push(format!("{}:{}", path.display.display(), line + 1));
                    }
                }
            }
        }

        Ok(())
    }
}

fn search_request(
    policy: &Policy,
    path: &str,
    needle: &str,
    workspace_path: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> krabb_core::Result<Vec<String>> {
    let workspace = workspace(workspace_path)?;

    let path = file_at(policy, path, workspace.as_deref())?;
    let mut hits = Vec::new();
    let mut budget = Search::with_cancel(cancel);

    search_at(&path, policy, needle, &mut hits, workspace.as_deref(), &mut budget, 0)?;
    Ok(hits)
}

fn read_text(file: std::fs::File) -> std::io::Result<String> {
    let mut bytes = Vec::new();

    file.take((FILE_LIMIT as u64).saturating_add(1)).read_to_end(&mut bytes)?;

    if bytes.len() > FILE_LIMIT {
        return Err(std::io::Error::new(ErrorKind::FileTooLarge, "file exceeds the size limit"));
    }

    String::from_utf8(bytes).map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))
}

#[cfg(test)]
// Some fixtures here serve only Unix tests.
#[cfg_attr(not(unix), allow(unused_imports, dead_code))]
mod tests {
    mod git;

    use super::{
        ENTRY_LIMIT, Placement, Policy, Reach, Sandbox, Shell, apply, call, call_with_sandbox,
        confined, denied, fetch_url_parse, file, git, list_confined, patch_paths, placement,
        public_ip, search, shell, shell_with, tool_specs,
    };

    use krabb_core::types::{Request, Response};
    use serde_json::json;

    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    static TEST_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn test_root(prefix: &str) -> PathBuf {
        let nonce = TEST_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);

        std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()))
    }

    fn policy(root: &Path) -> Policy {
        Policy { shell: Shell::Off, root: Some(root.to_path_buf()) }
    }

    #[cfg(windows)]
    #[test]
    fn directory_guards_prevent_parent_replacement() {
        let root = test_root("windows-directory-guards");

        std::fs::create_dir_all(root.join("parent")).unwrap();

        let guards = super::lock_parents(&root.join("parent/note"), false).unwrap();

        assert!(std::fs::rename(root.join("parent"), root.join("moved")).is_err());

        drop(guards);
        std::fs::rename(root.join("parent"), root.join("moved")).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validates_container_sandbox_configuration() {
        assert_eq!(Sandbox::parse(None, None).unwrap(), None);
        assert_eq!(Sandbox::parse(Some("off"), None).unwrap(), None);
        assert!(Sandbox::parse(None, Some("image:latest")).is_err());
        assert!(Sandbox::parse(Some("docker"), None).is_err());
        assert!(Sandbox::parse(Some("containerd"), Some("image:latest")).is_err());
        assert!(Sandbox::parse(Some("podman"), Some("unsafe image")).is_err());

        assert_eq!(
            Sandbox::parse(Some("docker"), Some("local/tool:latest")).unwrap(),
            Some(Sandbox { runtime: "docker".into(), image: "local/tool:latest".into() })
        );
    }

    #[cfg(unix)]
    #[test]
    fn command_output_fits_the_frame_after_escaping() {
        use std::os::unix::process::ExitStatusExt;

        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: vec![0; super::OUTPUT_LIMIT],
            stderr: vec![0xff; super::OUTPUT_LIMIT],
        };

        let value = super::command_output(&output);

        assert_eq!(value["truncated"], true);
        assert_eq!(value["status"], 0);
        assert!(serde_json::to_vec(&value).unwrap().len() <= super::RESULT_LIMIT);
        assert!(!value["stdout"].as_str().unwrap().is_empty());

        let small = std::process::Output { stdout: b"ok".to_vec(), stderr: vec![], ..output };

        assert_eq!(super::command_output(&small)["truncated"], false);
    }

    #[test]
    fn rejects_krabb_state_inside_a_wider_workspace() {
        let home = Path::new("/home/user/.config/krabb");

        let homes = [home.to_path_buf()];
        let config = Path::new("/home/user/.config/krabb");
        let split = [home.to_path_buf(), config.to_path_buf()];

        assert!(super::state(&home.join("credentials.key"), Path::new("/home/user"), &homes));
        assert!(!super::state(&home.join("workspace/a"), &home.join("workspace"), &homes));
        assert!(!super::state(Path::new("/home/user/a"), Path::new("/home/user"), &homes));
        assert!(!super::state(&home.join("credentials.key"), Path::new("/home/user"), &[]));
        assert!(super::state(&config.join("config.toml"), Path::new("/home/user"), &split));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn file_read_refuses_special_files_without_blocking() {
        let root = test_root("tools-read-fifo");

        fs::create_dir_all(&root).unwrap();

        let made = std::process::Command::new("mkfifo").arg(root.join("pipe")).status().unwrap();

        assert!(made.success());

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            call(&policy(&root), Request::call(1, "file_read", json!({"path": "pipe"}))),
        )
        .await
        .unwrap();

        assert!(result.unwrap_err().to_string().contains("not a regular file"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sandbox_mounts_repository_state_read_only() {
        let root = test_root("tools-sandbox-mounts");

        fs::create_dir_all(root.join(".git")).unwrap();

        let sandbox = Sandbox { runtime: "docker".into(), image: "local/tool:latest".into() };
        let process = sandbox.process("true", &root, &root.join("id")).unwrap();

        let args = process
            .as_std()
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert!(args.contains(&format!(
            "type=bind,source={},target=/workspace/.git,readonly",
            root.join(".git").display()
        )));

        assert!(!args.iter().any(|argument| argument.contains("/workspace/.krabb")));

        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn advertises_tool_schemas_for_enabled_operations() {
        let root = test_root("tools-list");

        fs::create_dir_all(&root).unwrap();

        let response =
            call(&policy(&root), Request::call(1, "tools/list", json!({}))).await.unwrap().unwrap();

        let definitions = &response.result.unwrap()["tools"];

        assert!(definitions.as_array().unwrap().iter().any(|tool| tool["name"] == "file_read"));
        assert!(definitions.as_array().unwrap().iter().any(|tool| tool["name"] == "web_fetch"));
        assert!(!definitions.as_array().unwrap().iter().any(|tool| tool["name"] == "shell_run"));
        assert!(tool_specs(true).iter().any(|tool| tool.name == "shell_run"));

        assert_eq!(
            definitions
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == "file_write")
                .unwrap()["schema"]["required"],
            json!(["path", "text"])
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn web_fetch_requires_safe_https_urls_and_public_addresses() {
        assert!(fetch_url_parse("https://example.com/article").is_ok());
        assert!(fetch_url_parse("https://example.com:444/article").is_err());
        assert!(fetch_url_parse("http://example.com/article").is_err());
        assert!(fetch_url_parse("https://user@example.com/").is_err());
        assert!(fetch_url_parse("https://localhost/").is_err());
        assert!(fetch_url_parse("https://service.internal/").is_err());

        assert!(public_ip("8.8.8.8".parse().unwrap()));
        assert!(public_ip("2606:4700:4700::1111".parse().unwrap()));
        assert!(!public_ip("127.0.0.1".parse().unwrap()));
        assert!(!public_ip("10.0.0.4".parse().unwrap()));
        assert!(!public_ip("169.254.169.254".parse().unwrap()));
        assert!(!public_ip("100.100.100.200".parse().unwrap()));
        assert!(!public_ip("::1".parse().unwrap()));
        assert!(!public_ip("fd00::1".parse().unwrap()));
        assert!(!public_ip("2001:db8::1".parse().unwrap()));
    }

    #[tokio::test]
    async fn web_fetch_rejects_non_https_requests_without_network_access() {
        let root = test_root("krabb-tools-fetch");

        fs::create_dir_all(&root).unwrap();

        assert!(
            call(
                &policy(&root),
                Request::call(9, "web_fetch", json!({"url": "http://example.com/"}))
            )
            .await
            .is_err()
        );

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn web_fetch_denies_private_ip_literals_before_connecting() {
        assert!(super::fetch_url("https://127.0.0.1/").await.is_err());
        assert!(super::fetch_url("https://[::1]/").await.is_err());
    }

    #[test]
    fn restricts_sandbox_command_to_the_active_workspace() {
        let root = test_root("krabb-tools-sandbox");
        let sandbox = Sandbox { runtime: "docker".into(), image: "local/tool:latest".into() };
        let command = sandbox.process("touch note", &root, Path::new("/tmp/container-id")).unwrap();

        let args = command
            .as_std()
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        for argument in [
            "--pull=never",
            "--read-only",
            "--network=none",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=128",
            "--memory=1g",
            "--cpus=2",
            "--tmpfs=/tmp:rw,noexec,nosuid,size=64m",
            "--entrypoint=sh",
            &format!("type=bind,source={},target=/workspace", root.display()),
            "local/tool:latest",
            "-lc",
            "touch note",
        ] {
            assert!(args.iter().any(|value| value == argument), "Missing argument: {argument}");
        }

        assert!(!args.iter().any(|value| value.contains("/var/run/docker.sock")));

        assert!(
            sandbox.process("true", Path::new("/tmp/work,space"), Path::new("/tmp/id")).is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn configured_sandbox_does_not_fall_back_to_host_shell() {
        let root = test_root("krabb-tools-sandbox");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let sandbox = Sandbox {
            runtime: "krabb-missing-container-runtime".into(),
            image: "local/tool:latest".into(),
        };

        assert!(
            shell_with("touch host-marker", &root, Placement::Container(&sandbox), false, None)
                .await
                .is_err()
        );

        assert!(!root.join("host-marker").exists());

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sandbox_smoke_runs_through_the_configured_runtime() {
        use std::os::unix::fs::PermissionsExt;

        let root = test_root("krabb-tools-sandbox-smoke");
        let runtime = root.join("runtime");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        fs::write(
            &runtime,
            "#!/bin/sh\ncase \"$1\" in\ncreate) while [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --cidfile) printf '%s\\n' 0123456789abcdef > \"$2\"; shift 2 ;;\n    -lc) shift; printf '%s' \"$1\" > script; exit 0 ;;\n    *) shift ;;\n  esac\ndone ;;\nstart) /bin/sh script ;;\nrm) exit 0 ;;\nesac\n",
        )
        .unwrap();

        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();

        let sandbox =
            Sandbox { runtime: runtime.display().to_string(), image: "local/tool:latest".into() };

        let output =
            shell_with("printf sandboxed", &root, Placement::Container(&sandbox), false, None)
                .await
                .unwrap();

        assert_eq!(String::from_utf8_lossy(&output.stdout), "sandboxed");
        assert!(!root.join("host-marker").exists());

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn retries_launch_while_an_executable_is_open_for_writing() {
        use std::{fs::OpenOptions, os::unix::fs::PermissionsExt, thread};

        let root = test_root("krabb-tools-executable-busy");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let executable = root.join("runtime");

        fs::write(&executable, "#!/bin/sh\nprintf launched\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let writable = OpenOptions::new().write(true).open(&executable).unwrap();

        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            drop(writable);
        });

        let output = super::capture(super::Command::new(&executable), None, super::Group::Child)
            .await
            .unwrap();

        release.join().unwrap();

        assert_eq!(String::from_utf8_lossy(&output.stdout), "launched");

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn writes_preserve_ordinary_permissions_and_keep_new_files_private() {
        use std::os::unix::fs::PermissionsExt;

        let root = test_root("write-permissions");

        fs::create_dir_all(&root).unwrap();

        let policy = policy(&root);
        let path = root.join("script");

        for mode in [None, Some(0o755), Some(0o640), Some(0o200), Some(0o6755)] {
            if let Some(mode) = mode {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            }

            call(
                &policy,
                Request::call(
                    1,
                    "file_write",
                    json!({
                        "path": "script", "text": "#!/bin/sh\nexit 0\n", "approve": true
                    }),
                ),
            )
            .await
            .unwrap();

            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
                mode.unwrap_or(0o600) & 0o777
            );

            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

            assert_eq!(fs::read_to_string(&path).unwrap(), "#!/bin/sh\nexit 0\n");
        }

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn tools_read_write_list_and_search_within_root() {
        let root = test_root("krabb-tools");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let policy = Arc::new(policy(&root));

        let write = call(
            &policy,
            Request::call(
                1,
                "file_write",
                json!({"path": "note.txt", "text": "hello", "approve": true}),
            ),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(write.result.unwrap()["ok"], true);

        call(
            &policy,
            Request::call(
                11,
                "file_write",
                json!({"path": "a/b/note.txt", "text": "nested", "approve": true}),
            ),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(fs::read_to_string(root.join("a/b/note.txt")).unwrap(), "nested");

        let read = call(&policy, Request::call(2, "file_read", json!({"path": "note.txt"})))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(read.result.unwrap()["text"], "hello");

        let nested = root.join("nested");

        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("nested.txt"), "nested").unwrap();

        let nested_read = call(
            &policy,
            Request::call(
                8,
                "file_read",
                json!({"path": "nested.txt", "workspace": nested.display().to_string()}),
            ),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(nested_read.result.unwrap()["text"], "nested");

        assert!(call(
            &policy,
            Request::call(
                9,
                "file_read",
                json!({"path": "nested.txt", "workspace": root.parent().unwrap().display().to_string()}),
            ),
        )
        .await
        .is_err());

        let listed = call(&policy, Request::call(3, "file_list", json!({"path": "."})))
            .await
            .unwrap()
            .unwrap();

        assert!(
            listed.result.unwrap()["items"]
                .as_array()
                .is_some_and(|items| { items.iter().any(|item| item == "note.txt") })
        );

        let mut hits = Vec::new();

        search(&root, &policy, "ell", &mut hits).unwrap();

        assert_eq!(hits.len(), 1);

        assert!(file(&policy, "../outside").is_err());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn list_enforces_entry_limit_while_reading() {
        let root = test_root("krabb-tools-list");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        for index in 0..=ENTRY_LIMIT {
            fs::File::create(root.join(format!("entry-{index}"))).unwrap();
        }

        let path = confined(&policy(&root), ".", None, false).unwrap();
        let error = list_confined(&path).unwrap_err();

        assert_eq!(error.to_string(), "List exceeds the entry limit");

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn search_skips_symlinks() {
        use std::os::unix::fs::symlink;

        let root = test_root("krabb-tools-link");
        let outside = test_root("krabb-tools-outside");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_file(&outside);

        fs::create_dir_all(&root).unwrap();
        fs::write(&outside, "secret").unwrap();
        symlink(&outside, root.join("outside")).unwrap();

        let mut hits = Vec::new();

        search(&root, &policy(&root), "secret", &mut hits).unwrap();

        assert!(hits.is_empty());

        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_file(outside);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_dangling_write_symlinks() {
        use std::os::unix::fs::symlink;

        let root = test_root("krabb-tools-dangling");
        let outside = test_root("krabb-tools-dangling-target");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_file(&outside);

        fs::create_dir_all(&root).unwrap();
        symlink(&outside, root.join("dangling")).unwrap();

        let result = call(
            &Arc::new(policy(&root)),
            Request::call(
                1,
                "file_write",
                json!({"path": "dangling", "text": "secret", "approve": true}),
            ),
        )
        .await;

        assert!(result.is_err());
        assert!(!outside.exists());

        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_file(outside);
    }

    #[test]
    fn search_enforces_workload_limits() {
        let cancel = Arc::new(super::AtomicBool::new(true));
        let mut budget = super::Search::with_cancel(cancel);

        assert!(budget.visit(0, false).is_err());

        let mut budget = super::Search::new();

        budget.nodes = super::SEARCH_NODES;

        assert!(budget.visit(0, false).is_err());

        let mut budget = super::Search::new();

        budget.bytes = super::SEARCH_BYTES;

        assert!(budget.read(1).is_err());

        let mut budget = super::Search::new();

        assert!(budget.visit(super::SEARCH_DEPTH + 1, false).is_err());

        let mut budget = super::Search::new();

        budget.files = super::SEARCH_FILES;

        assert!(budget.visit(0, false).is_err());

        let mut budget = super::Search::new();

        budget.directories = super::SEARCH_DIRECTORIES;

        assert!(budget.visit(0, true).is_err());
    }

    #[tokio::test]
    async fn shell_requires_approval() {
        let root = test_root("krabb-tools-shell");

        fs::create_dir_all(&root).unwrap();

        let policy = Arc::new(policy(&root));

        let error = call(&policy, Request::call(1, "shell_run", json!({"command": "pwd"})))
            .await
            .unwrap_err();

        assert!(error.to_string().contains("disabled"));

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn tools_validate_requests_and_can_run_approved_shell() {
        let root = test_root("krabb-tools-approved");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let mut approved = policy(&root);

        approved.shell = Shell::On;

        let output = call(
            &approved,
            Request::call(1, "shell_run", json!({"command": "pwd", "approve": true})),
        )
        .await;

        assert_eq!(output.unwrap().unwrap().result.unwrap()["status"], 0);

        assert!(call(&approved, Request::call(2, "file_read", json!({}))).await.is_err());

        assert!(
            call(&approved, Request::call(3, "file_write", json!({"path": "x"}))).await.is_err()
        );

        assert!(
            call(
                &approved,
                Request::call(3, "file_write", json!({"path": "blocked/file", "text": "x"}))
            )
            .await
            .is_err()
        );

        assert!(!root.join("blocked").exists());

        assert!(
            call(&approved, Request::call(4, "file_write", json!({"path": "x", "text": "x"})))
                .await
                .is_err()
        );

        assert!(call(&approved, Request::call(5, "file_search", json!({}))).await.is_err());

        assert!(
            call(&approved, Request::call(6, "file_list", json!({"path": "missing"})))
                .await
                .is_err()
        );

        for args in [vec!["status"], vec!["diff"], vec!["worktree", "list"]] {
            let git = call(
                &approved,
                Request::call(7, "git_run", json!({"args": args, "approve": true})),
            )
            .await;

            assert!(git.unwrap().unwrap().result.unwrap()["status"].is_number());
        }

        assert!(
            call(
                &approved,
                Request::call(
                    7,
                    "git_run",
                    json!({"args": ["worktree", "add", "../copy"], "approve": true})
                )
            )
            .await
            .is_err()
        );

        assert!(
            call(
                &approved,
                Request::call(
                    7,
                    "git_run",
                    json!({"args": ["worktree", "add", "--detach", "../copy"], "approve": true})
                )
            )
            .await
            .is_err()
        );

        assert!(
            call(
                &approved,
                Request::call(
                    7,
                    "git_run",
                    json!({"args": ["worktree", "remove", "../copy"], "approve": true})
                )
            )
            .await
            .is_err()
        );

        let active = root.join("active");
        let sibling = root.join("sibling");

        fs::create_dir_all(&active).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        assert!(
            call(
                &approved,
                Request::call(
                    7,
                    "git_run",
                    json!({
                        "args": ["worktree", "remove", sibling.display().to_string()],
                        "workspace": active.display().to_string(),
                        "approve": true
                    }),
                ),
            )
            .await
            .is_err()
        );

        assert!(
            call(
                &approved,
                Request::call(7, "git_run", json!({"args": ["status", 1], "approve": true}))
            )
            .await
            .is_err()
        );

        assert!(
            call(
                &approved,
                Request::call(8, "git_run", json!({"args": ["reset"], "approve": true}))
            )
            .await
            .is_err()
        );

        assert!(call(&approved, Request::call(9, "unknown", json!({}))).await.unwrap().is_none());

        let note =
            Request::Note { jsonrpc: "2.0".into(), method: "list".into(), params: json!({}) };

        assert!(call(&approved, note).await.unwrap().is_none());
        assert!(file(&Policy { root: None, ..approved }, ".").is_err());

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn approved_worktrees_do_not_run_hooks() {
        use std::os::unix::fs::PermissionsExt;

        let root = test_root("krabb-tools-worktree");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("README"), "test\n").unwrap();

        for args in [
            vec!["init".into()],
            vec!["config".into(), "user.email".into(), "test@example.com".into()],
            vec!["config".into(), "user.name".into(), "Krabb Test".into()],
            vec!["config".into(), "commit.gpgsign".into(), "false".into()],
            vec!["add".into(), "README".into()],
            vec!["commit".into(), "-qm".into(), "initial".into()],
        ] {
            let output = git(&args, &root).await.unwrap();

            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let marker = root.join("hook-ran");

        let hook = root.join(".git/hooks/post-checkout");

        fs::write(&hook, format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display())).unwrap();

        let mut permissions = fs::metadata(&hook).unwrap().permissions();

        permissions.set_mode(0o700);
        fs::set_permissions(&hook, permissions).unwrap();

        let target = root.join("copy");

        let result = call(
            &Arc::new(Policy { shell: Shell::On, ..policy(&root) }),
            Request::call(
                1,
                "git_run",
                json!({
                    "args": ["worktree", "add", target.display().to_string()],
                    "approve": true
                }),
            ),
        )
        .await
        .unwrap()
        .unwrap();

        let payload = result.result.unwrap();

        assert_eq!(
            payload["status"], 0,
            "git worktree add failed: stdout={} stderr={}",
            payload["stdout"], payload["stderr"]
        );

        assert!(target.join("README").is_file());
        assert!(!marker.exists());

        let outside = test_root("krabb-tools-outside").join("elsewhere");

        let added = git(&["worktree".into(), "add".into(), outside.display().to_string()], &root)
            .await
            .unwrap();

        assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));

        let removed = call(
            &Arc::new(Policy { shell: Shell::On, ..policy(&root) }),
            Request::call(
                2,
                "git_run",
                json!({"args": ["worktree", "remove", "elsewhere"], "approve": true}),
            ),
        )
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

        assert_ne!(removed["status"], 0);
        assert!(outside.join("README").is_file());

        let _ = fs::remove_dir_all(outside.parent().unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn tools_cover_command_helpers_and_missing_workspace() {
        let root = test_root("krabb-tools-helpers");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        assert!(shell("printf hello", &root).await.unwrap().status.success());
        assert!(git(&["status".into()], &root).await.is_ok());

        assert!(denied("Already denied.").to_string().ends_with("Already denied."));

        assert!(
            file(&Policy { root: Some(root.join("missing")), shell: Shell::Off }, ".").is_err()
        );

        assert!(search(&root.join("missing"), &policy(&root), "x", &mut Vec::new()).is_ok());

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn selected_workspace_replaces_the_default_root_without_escaping_it() {
        let default_root = test_root("krabb-tools-default-root");
        let selected_root = test_root("krabb-tools-selected-root");
        let outside_file = test_root("krabb-tools-outside-file");
        let _ = fs::remove_dir_all(&default_root);
        let _ = fs::remove_dir_all(&selected_root);
        let _ = fs::remove_file(&outside_file);

        fs::create_dir_all(&default_root).unwrap();
        fs::create_dir_all(&selected_root).unwrap();
        fs::write(selected_root.join("README.md"), "session workspace").unwrap();
        fs::write(&outside_file, "outside session workspace").unwrap();

        let selected = call(
            &policy(&default_root),
            Request::call(
                1,
                "file_list",
                json!({"path": ".", "workspace": selected_root.display().to_string()}),
            ),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(selected.result.unwrap()["items"], json!(["README.md"]));

        let outside = call(
            &policy(&default_root),
            Request::call(
                2,
                "file_read",
                json!({
                    "path": outside_file.display().to_string(),
                    "workspace": selected_root.display().to_string(),
                }),
            ),
        )
        .await;

        assert!(outside.is_err());

        let _ = fs::remove_dir_all(default_root);
        let _ = fs::remove_dir_all(selected_root);
        let _ = fs::remove_file(outside_file);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shell_starts_with_pwd_naming_its_directory() {
        let root = test_root("krabb-tools-pwd");

        fs::create_dir_all(&root).unwrap();

        let output = shell("printf %s \"$PWD\"", &root).await.unwrap();

        assert_eq!(String::from_utf8_lossy(&output.stdout), root.display().to_string());
        assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));

        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn shell_stops_background_processes_after_completion() {
        let root = test_root("krabb-tools-group");
        let marker = root.join("marker");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        #[cfg(unix)]
        let command = "(sleep 1; touch marker) >/dev/null 2>&1 &";

        #[cfg(windows)]
        let command = {
            fs::write(
                root.join("background.cmd"),
                "@echo off\r\necho ready > ready\r\nping -n 20 127.0.0.1 > nul\r\necho leaked > marker\r\n",
            )
            .unwrap();
            fs::write(
                root.join("parent.cmd"),
                "@echo off\r\nstart \"\" /b cmd /c .\\background.cmd >nul 2>&1\r\n:wait\r\nif not exist ready goto wait\r\n",
            )
            .unwrap();

            // The shell never runs programs from the workspace by bare name, so name the path.
            r".\parent.cmd"
        };

        assert!(shell(command, &root).await.unwrap().status.success());

        tokio::time::sleep(Duration::from_millis(2_500)).await;

        assert!(!marker.exists());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shell_placement_prefers_a_configured_container() {
        let sandbox = Sandbox::parse(Some("docker"), Some("local/tool:latest")).unwrap().unwrap();

        let reach = Reach { hidden: vec!["/home/user/.ssh".into()], home: None };

        assert_eq!(placement(Some(&sandbox), Some(&reach)), Placement::Container(&sandbox));
        assert_eq!(placement(Some(&sandbox), None), Placement::Container(&sandbox));
        assert_eq!(placement(None, Some(&reach)), Placement::Sandbox(&reach));
        assert_eq!(placement(None, None), Placement::Host);
        assert_eq!(Placement::Container(&sandbox).reach(), Err(&sandbox));
        assert_eq!(Placement::Sandbox(&reach).reach(), Ok(Some(&reach)));
        assert_eq!(Placement::Host.reach(), Ok(None));
    }

    #[test]
    fn each_level_adds_its_folders_and_only_host_runs_unconfined() {
        let reach = Reach { hidden: Vec::new(), home: Some("/home/ada".into()) };
        let root = Path::new("/work");
        let roots = |level| reach.bound(root, level).map(|bound| bound.roots);

        assert_eq!(roots(None), Some(vec![root.to_path_buf()]));
        assert_eq!(roots(Some("workspace")), Some(vec![root.to_path_buf()]));
        assert_eq!(roots(Some("system")), Some(vec![root.to_path_buf(), "/".into()]));
        assert_eq!(roots(Some("host")), None);

        assert_eq!(roots(Some("home")), Some(vec![root.to_path_buf(), "/home/ada".into()]));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn os_sandbox_keeps_shell_and_git_inside_the_workspace() {
        let base = test_root("krabb-tools-confined");
        let root = base.join("workspace");
        let home = base.join("home");
        let _ = fs::remove_dir_all(&base);

        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("credentials.json"), "secret-token").unwrap();

        let reach = Reach { hidden: vec![home.clone()], home: None };

        if krabb_process::Mechanism::current().is_none() {
            assert_eq!(std::env::consts::OS, "linux", "the macOS sandbox is unavailable");

            eprintln!("Landlock is unavailable; skipping the OS sandbox test.");
            return;
        }

        fs::write(base.join("readable"), "public").unwrap();

        let policy = Policy { shell: Shell::On, ..policy(&root) };

        let run_at = |command: String, level: &'static str| {
            let policy = policy.clone();
            let reach = reach.clone();

            async move {
                let request = Request::call(
                    1,
                    "shell_run",
                    json!({"command": command, "approve": true, "reach": level}),
                );

                call_with_sandbox(&policy, request, Placement::Sandbox(&reach))
                    .await
                    .unwrap()
                    .unwrap()
                    .result
                    .unwrap()
            }
        };

        let run = |command: String| run_at(command, "workspace");
        let written = run("printf inside > note && cat note".into()).await;

        assert_eq!(written["status"], 0, "{written}");
        assert_eq!(written["stdout"], "inside");

        let secret = run(format!("cat '{}'", home.join("credentials.json").display())).await;

        assert_ne!(secret["status"], 0);
        assert!(!secret["stdout"].as_str().unwrap().contains("secret-token"));

        let outside = run(format!("printf x > '{}'", base.join("escaped").display())).await;

        assert_ne!(outside["status"], 0);
        assert!(!base.join("escaped").exists());

        let credentials = format!("cat '{}'", home.join("credentials.json").display());
        let wide = run_at(credentials, "system").await;

        assert_ne!(wide["status"], 0);
        assert!(!wide["stdout"].as_str().unwrap().contains("secret-token"));

        let public = run_at(format!("cat '{}'", base.join("readable").display()), "system").await;

        assert_eq!(public["stdout"], "public", "{public}");

        let planted = run_at(format!("printf x > '{}'", base.join("planted").display()), "system");

        assert_ne!(planted.await["status"], 0);
        assert!(!base.join("planted").exists(), "a wider level must stay read-only");

        let open = run_at(format!("cat '{}'", home.join("credentials.json").display()), "host");

        assert_eq!(open.await["stdout"], "secret-token");

        if cfg!(target_os = "linux") {
            assert_git_runs_confined(&policy, &reach, &root).await;
        }

        let _ = fs::remove_dir_all(base);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_member_shell_in_its_conversation_folder_cannot_read_another_channel() {
        let base = test_root("krabb-tools-folders");
        let own = base.join("folders/telegram-1");
        let other = base.join("folders/discord-2");
        let _ = fs::remove_dir_all(&base);

        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("plan.txt"), "discord plan").unwrap();

        if krabb_process::Mechanism::current().is_none() {
            assert_eq!(std::env::consts::OS, "linux", "the macOS sandbox is unavailable");

            return;
        }

        let reach = Reach { hidden: vec![base.join("credentials.json")], home: None };
        let policy = Policy { shell: Shell::On, ..policy(&base) };
        let command = format!("cat '{}'", other.join("plan.txt").display());

        let params = json!({
            "command": command, "approve": true, "reach": "workspace",
            "workspace": own.display().to_string()
        });

        let output = call_with_sandbox(
            &policy,
            Request::call(1, "shell_run", params),
            Placement::Sandbox(&reach),
        )
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

        assert_ne!(output["status"], 0, "{output}");
        assert!(!output["stdout"].as_str().unwrap().contains("discord plan"));

        let _ = fs::remove_dir_all(base);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn assert_git_runs_confined(policy: &Policy, reach: &Reach, root: &Path) {
        assert!(git(&["init".into()], root).await.unwrap().status.success());

        let status = call_with_sandbox(
            policy,
            Request::call(2, "git_run", json!({"args": ["status"], "approve": true})),
            Placement::Sandbox(reach),
        )
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

        assert_eq!(status["status"], 0, "{status}");

        let patch = "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+patched\n";

        let patched = call_with_sandbox(
            policy,
            Request::call(3, "file_patch", json!({"text": patch, "approve": true})),
            Placement::Sandbox(reach),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(patched.result.unwrap()["ok"], true);
        assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "patched\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_shell_runs_as_the_user_in_its_own_process_group() {
        let root = test_root("krabb-tools-host-shell");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let output = shell("echo $$; ps -o pgid= -p $$; id -u; pwd -P", &root).await.unwrap();

        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines = stdout.lines().map(str::trim).collect::<Vec<_>>();

        let own = rustix::process::getpgrp().as_raw_pid().to_string();
        let user = rustix::process::getuid().as_raw().to_string();
        let workspace = fs::canonicalize(&root).unwrap();

        assert_eq!(lines[0], lines[1]);
        assert_ne!(lines[1], own);
        assert_eq!(lines[2], user);
        assert_eq!(Path::new(lines[3]), workspace);

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn only_an_elevated_shell_may_gain_privileges_and_it_has_no_terminal() {
        let root = test_root("krabb-tools-elevated-shell");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let probe = "echo $$; cut -d' ' -f6 /proc/$$/stat; grep NoNewPrivs /proc/$$/status; \
                     echo ${SUDO_ASKPASS:-unset}";

        let status = fs::read_to_string("/proc/self/status").unwrap();
        let inherited = status.lines().find(|line| line.starts_with("NoNewPrivs")).unwrap();

        let elevated = shell_with(probe, &root, Placement::Host, true, None).await.unwrap();
        let locked = shell_with(probe, &root, Placement::Host, false, None).await.unwrap();

        assert!(elevated.status.success(), "{}", String::from_utf8_lossy(&elevated.stderr));

        let stdout = String::from_utf8_lossy(&elevated.stdout);
        let lines = stdout.lines().map(str::trim).collect::<Vec<_>>();

        assert_eq!(lines[0], lines[1], "the shell leads its own session, so it has no terminal");
        assert_eq!(lines[2], inherited.trim());
        assert_eq!(lines[3], "unset");
        assert!(String::from_utf8_lossy(&locked.stdout).contains("NoNewPrivs:\t1"));

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_shell_timeout_stops_its_process_group() {
        let root = test_root("krabb-tools-host-timeout");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();

        let command = "sleep 60 & echo $! > child; echo ready > ready; wait";
        let call = shell(command, &root);

        tokio::pin!(call);

        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                tokio::select! {
                    result = &mut call => panic!("shell ended before timeout: {result:?}"),

                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        if root.join("ready").is_file() {
                            break;
                        }
                    }
                }
            }
        })
        .await
        .unwrap();

        let child = fs::read_to_string(root.join("child")).unwrap().trim().to_owned();

        tokio::time::pause();
        tokio::time::advance(super::COMMAND_LIMIT + Duration::from_secs(1)).await;
        tokio::time::resume();

        let error = call.await.unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);

        let mut stopped = false;

        for _ in 0..300 {
            let state = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &child])
                .output()
                .unwrap();

            let state = String::from_utf8_lossy(&state.stdout);

            if state.trim().is_empty() || state.trim_start().starts_with('Z') {
                stopped = true;
                break;
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        assert!(stopped, "background child {child} outlived the timeout");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn process_cleanup_rejects_its_own_group() {
        let group = u32::try_from(rustix::process::getpgrp().as_raw_pid()).unwrap();

        assert!(super::external_group(group).is_none());
        assert!(super::external_group(u32::MAX).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bounds_command_output() {
        let mut command = tokio::process::Command::new("sh");

        command.args(["-c", "yes output"]);

        let error = super::capture(command, None, super::Group::Child).await.unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);

        let response =
            Response::ok(1, json!({"stdout": "x".repeat(super::OUTPUT_LIMIT), "stderr": ""}));

        assert!(serde_json::to_vec(&response).unwrap().len() < krabb_core::jsonl::MAX);
        assert!(super::response(1, json!({"stdout": "x"})).unwrap().is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn git_filters_require_shell_authorization_and_approval() {
        let root = test_root("git-filter-authorization");

        fs::create_dir_all(&root).unwrap();

        for args in [vec!["init"], vec!["config", "filter.probe.clean", "touch filter-ran; cat"]] {
            assert!(
                git(&args.into_iter().map(str::to_owned).collect::<Vec<_>>(), &root)
                    .await
                    .unwrap()
                    .status
                    .success()
            );
        }

        fs::write(root.join("note"), "before\n").unwrap();

        assert!(git(&["add".into(), "note".into()], &root).await.unwrap().status.success());

        fs::write(root.join(".gitattributes"), "note filter=probe\n").unwrap();
        fs::write(root.join("note"), "after\n").unwrap();

        for (shell, approved) in [(Shell::Off, true), (Shell::Ask, false), (Shell::On, false)] {
            let policy = Policy { shell, ..policy(&root) };

            assert!(
                call(
                    &policy,
                    Request::call(1, "git_run", json!({"args": ["diff"], "approve": approved}))
                )
                .await
                .is_err()
            );

            assert!(!root.join("filter-ran").exists());
        }

        let policy = Policy { shell: Shell::On, ..policy(&root) };
        let sandbox = Sandbox { runtime: "unused".into(), image: "unused".into() };

        for name in ["git_run", "file_patch"] {
            assert!(
                super::call_with_sandbox(
                    &policy,
                    Request::call(2, name, json!({"args": ["diff"], "approve": true})),
                    Placement::Container(&sandbox),
                )
                .await
                .is_err()
            );

            assert!(!root.join("filter-ran").exists());
        }

        assert!(
            call(&policy, Request::call(2, "git_run", json!({"args": ["diff"], "approve": true})))
                .await
                .is_ok()
        );

        assert!(root.join("filter-ran").exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn applies_approved_patches() {
        let root = test_root("krabb-tools-patch");
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("note.txt"), "before\n").unwrap();

        assert!(git(&["init".into()], &root).await.unwrap().status.success());
        assert!(git(&["add".into(), "note.txt".into()], &root).await.unwrap().status.success());

        let patch = "diff --git a/note.txt b/note.txt\nindex 8f6f5f0..9d5e3f4 100644\n--- a/note.txt\n+++ b/note.txt\n@@ -1 +1 @@\n-before\n+after\n";

        assert!(apply(&root, patch, true).await.unwrap().status.success());

        let policy = Arc::new(Policy { shell: Shell::On, ..policy(&root) });

        assert!(
            call(&policy, Request::call(1, "file_patch", json!({"text": patch}))).await.is_err()
        );

        assert!(
            patch_paths(
                &policy,
                "diff --git a/note.txt b/../../outside\n--- a/note.txt\n+++ b/../../outside\n"
            )
            .is_err()
        );

        for mode in [
            "new file mode 120000",
            "new mode 120000",
            "new file mode 160000",
            "new file mode 100120000",
        ] {
            let link = format!(
                "diff --git a/link b/link\n{mode}\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+/etc\n"
            );

            assert!(
                patch_paths(&policy, &link).unwrap_err().to_string().contains("regular files"),
                "{mode}"
            );
        }

        assert!(
            patch_paths(&policy, "diff --git a/f b/f\nrename old note.txt\nrename new ../out\n")
                .is_err()
        );

        let comment = concat!(
            "diff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,2 @@\n",
            "--- drop /etc/old\n+++ ../kept\n select 1;\n"
        );

        assert!(patch_paths(&policy, comment).is_ok());

        // Lines past the hunk's counts are headers again.
        let past = format!("{comment}--- a/../../outside\n+++ b/../../outside\n");

        assert!(patch_paths(&policy, &past).is_err());

        assert!(
            patch_paths(&policy, "--- x/note.txt\n+++ x/note.txt\n")
                .unwrap_err()
                .to_string()
                .contains("a/ or b/")
        );

        assert!(
            patch_paths(
                &policy,
                "diff --git a/run.sh b/run.sh\nnew file mode 100755\n--- /dev/null\n+++ b/run.sh\n"
            )
            .is_ok()
        );

        assert!(
            patch_paths(
                &policy,
                concat!(
                    "diff --git \"a/\\056krabb/x\" \"b/\\056krabb/x\"\n",
                    "--- /dev/null\n+++ \"b/\\056krabb/x\"\n"
                )
            )
            .unwrap_err()
            .to_string()
            .contains("unquoted")
        );

        let result =
            call(&policy, Request::call(2, "file_patch", json!({"text": patch, "approve": true})))
                .await
                .unwrap()
                .unwrap();

        assert_eq!(result.result.unwrap()["ok"], true);
        assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "after\n");

        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod isolation {
    use super::*;

    #[tokio::test]
    async fn file_tools_protect_runtime_metadata_and_other_conversations() {
        let root =
            std::env::temp_dir().join(format!("krabb-tool-isolation-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(root.join(".krabb/worktrees/other")).unwrap();
        std::fs::create_dir_all(root.join(".krabb/media")).unwrap();
        std::fs::write(root.join(".krabb/worktrees/other/private.txt"), "secret needle").unwrap();
        std::fs::write(root.join(".krabb/media/note.txt"), "attachment").unwrap();

        let policy = Arc::new(Policy { root: Some(root.clone()), ..Policy::default() });

        assert!(file_at(&policy, ".krabb/worktrees/other/private.txt", None).is_err());

        for path in [".git/config", ".GIT", ".KrAbB/sessions", ".git.", ".git:stream"] {
            assert!(file_at(&policy, path, None).is_err(), "{path}");
        }

        std::fs::create_dir_all(root.join(".GIT")).unwrap();
        std::fs::write(root.join(".GIT/hidden.txt"), "secret needle").unwrap();

        assert!(file_at(&policy, ".krabb/media/note.txt", None).is_ok());

        let result =
            call(&policy, Request::call(1, "file_search", json!({"path":".","text":"needle"})))
                .await
                .unwrap()
                .unwrap()
                .result
                .unwrap();

        assert!(!result.to_string().contains("private.txt"));
        assert!(!result.to_string().contains("hidden.txt"));

        std::fs::remove_dir_all(root).unwrap();
    }
}
