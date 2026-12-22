//! Runs typed session commands and contained or host terminal commands.

use super::*;

pub(super) async fn session_command(
    request: &IpcRequest,
    state: &State,
    output: &mut tokio::net::tcp::OwnedWriteHalf,
) -> io::Result<()> {
    let Some(id) = request.params["id"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.command.id is required."),
        )
        .await;
    };

    let Some(owner) = request.params["owner"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.command.owner is required."),
        )
        .await;
    };

    let client_id = match requester(request, state, "session.command") {
        Ok(client) => client,

        Err(message) => {
            return write_frame(output, IpcResponse::fail(request.id, -32602, message)).await;
        }
    };

    let _reservation = match Reservation::acquire(state, id, owner) {
        Ok(reservation) => reservation,

        Err(error) => {
            return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string()))
                .await;
        }
    };

    let (command, workspace) = {
        let snapshot = (|| {
            let sessions =
                state.sessions.lock().map_err(|error| (-32000, lock(error).to_string()))?;

            let session =
                sessions.sessions.get(id).ok_or((-32004, "Session was not found.".to_owned()))?;

            let Some(message) = session.conversation().next_back().filter(|message| {
                message.role == Role::User && message.sender.as_deref() == Some(client_id)
            }) else {
                return Err((-32602, "The terminal command was not saved.".to_owned()));
            };

            let command = message
                .content
                .iter()
                .find_map(|content| match content {
                    Content::Text { text } => text.strip_prefix('!').map(str::to_owned),
                    _ => None,
                })
                .ok_or((
                    -32602,
                    "session.command requires a message beginning with !.".to_owned(),
                ))?;

            Ok((command, session.workspace.clone()))
        })();

        match snapshot {
            Ok(snapshot) => snapshot,

            Err((code, message)) => {
                return write_frame(output, IpcResponse::fail(request.id, code, message)).await;
            }
        }
    };

    let workspace = workspace.as_deref().map(Path::new).unwrap_or(state.root.as_path());

    let grant = state.sessions.lock().ok().map(|store| {
        let source = crate::sharing::Principal::Client(client_id.into());

        crate::access::turn(&state.config, source, client_id, store.sessions.get(id))
    });

    let Some(grant) = grant else {
        return write_frame(output, IpcResponse::fail(request.id, -32000, crate::state::POISONED))
            .await;
    };

    let shell = state.client(client_id).is_ok_and(|client| client.shell.load(Ordering::Acquire));

    let folder = match shell.then(|| crate::access::files::folder(&grant, id, Some(workspace))) {
        Some(Ok(folder)) => folder,
        None => None,

        Some(Err(error)) => {
            let message = crate::sentence(error.to_string());

            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }
    };

    let workspace = folder.as_deref().unwrap_or(workspace);
    let cancel = crate::cancellation(&state.cancels, id);

    let result = async {
        let shell = state.client(client_id)?.shell.load(Ordering::Acquire);

        let contained =
            matches!(crate::permissions::Place::current(), crate::permissions::Place::Container(_));

        let text = if shell && contained {
            let caller = (client_id, id, grant);

            contained_command(state, caller, request.id, &command, workspace, &cancel)
                .await
                .unwrap_or_else(|error| {
                    format!("Command failed: {}", crate::sentence(error.to_string()))
                })
        } else if shell {
            let (notices, mut receiver) = tokio::sync::mpsc::channel(8);
            let confinement = terminal_confinement(state, &grant, workspace).map_err(|error| {
                io::Error::new(error.kind(), format!("its sandbox could not be set up: {error}"))
            });

            let command_task = async {
                run_terminal_command(
                    &command,
                    workspace,
                    // A sandbox that cannot be built is told like any other failed command.
                    confinement?.as_ref(),
                    notices,
                    Arc::clone(&cancel),
                    tokio::time::Instant::now() + crate::TURN_LIMIT,
                )
                .await
            };

            tokio::pin!(command_task);
            let text = loop {
                tokio::select! {
                    result = &mut command_task => {
                        break result.unwrap_or_else(|error| {
                            format!("Command failed: {}", crate::sentence(error.to_string()))
                        });
                    }

                    notice = receiver.recv() => {
                        let Some(notice) = notice else { continue };

                        if let Err(error) = write_stream_notice(output, request.id, notice).await {
                            receiver.close();
                            cancel.request();
                            let _ = command_task.await;

                            return Err(error);
                        }
                    }
                }
            };

            while let Some(notice) = receiver.recv().await {
                write_stream_notice(output, request.id, notice).await?;
            }

            text
        } else {
            format!(
                "Shell access is disabled in the running daemon. Enable `clients.{client_id}.shell` \
                 in {}.",
                crate::home::at(&state.home, "config.toml").display()
            )
        };

        let assistant = Message {
            id: format!("{client_id}-system-command-{}-{}", crate::now(), request.id),
            session: id.into(),
            role: Role::Assistant,
            sender: None,
            content: vec![Content::Text { text: crate::clip(text.clone(), DETAIL_LIMIT) }],
        };

        if let Err(error) = state
            .sessions
            .lock()
            .map_err(lock)
            .and_then(|mut sessions| sessions.append(id, assistant))
        {
            return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string()))
                .await;
        }

        write_frame(output, IpcResponse::ok(request.id, json!({"done": true, "text": text}))).await
    }
    .await;

    if result.is_err()
        && let Ok(mut sessions) = state.sessions.lock()
    {
        let _ = sessions.set_status(id, "idle");
    }

    let _ = crate::acknowledge(&state.cancels, id);

    result
}

pub(super) async fn run_terminal_command(
    command: &str,
    workspace: &Path,
    confinement: Option<&krabb_process::Confinement>,
    notices: tokio::sync::mpsc::Sender<crate::StreamNotice>,
    cancel: Arc<crate::Cancellation>,
    deadline: tokio::time::Instant,
) -> io::Result<String> {
    let mut process = terminal_shell(command, confinement)?;

    strip_secrets(&mut process, std::env::vars_os().map(|(name, _)| name));

    #[cfg(windows)]
    let process_job = krabb_process::TerminalJob::new()?;

    #[cfg(windows)]
    process.creation_flags(krabb_process::CREATE_SUSPENDED);

    process
        .current_dir(workspace)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    process.stdin(std::process::Stdio::piped());

    #[cfg(target_os = "linux")]
    let _ = krabb_process::restrict_process_group(process.as_std_mut());

    let mut child = process.spawn()?;
    let process_id = child.id();

    #[cfg(unix)]
    let _containment = process_id.map(TerminalContainment::new);

    #[cfg(unix)]
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(b"\n").await?;
    }

    #[cfg(windows)]
    {
        let Some(process_id) = process_id else {
            let _ = child.kill().await;
            let _ = child.wait().await;

            return Err(io::Error::other("The shell process ID is unavailable."));
        };

        if let Err(error) = process_job.assign_and_resume(process_id) {
            process_job.terminate();
            let _ = child.kill().await;
            let _ = child.wait().await;

            return Err(error);
        }
    }

    let stdout =
        child.stdout.take().ok_or_else(|| io::Error::other("Shell stdout was not captured."))?;

    let stderr =
        child.stderr.take().ok_or_else(|| io::Error::other("Shell stderr was not captured."))?;

    let text = Arc::new(Mutex::new(String::new()));

    let mut stdout_task =
        tokio::spawn(stream_terminal_output(stdout, notices.clone(), Arc::clone(&text)));

    let mut stderr_task = tokio::spawn(stream_terminal_output(stderr, notices, Arc::clone(&text)));

    let completion = {
        let completion = async {
            let status = child.wait().await?;

            (&mut stdout_task).await.map_err(|error| io::Error::other(error.to_string()))??;
            (&mut stderr_task).await.map_err(|error| io::Error::other(error.to_string()))??;

            Ok::<_, io::Error>(status)
        };

        tokio::pin!(completion);

        tokio::select! {
            result = tokio::time::timeout_at(deadline, &mut completion) => Some(result),
            _ = cancel.cancelled() => None,
        }
    };

    let status = match completion {
        Some(Ok(status)) => status?,

        Some(Err(_)) => {
            terminate_terminal_process(
                process_id,
                &mut child,
                #[cfg(windows)]
                &process_job,
            )
            .await;
            stop_terminal_readers(&mut stdout_task, &mut stderr_task).await;

            return Err(io::Error::new(io::ErrorKind::TimedOut, "Shell command timed out."));
        }

        None => {
            terminate_terminal_process(
                process_id,
                &mut child,
                #[cfg(windows)]
                &process_job,
            )
            .await;
            stop_terminal_readers(&mut stdout_task, &mut stderr_task).await;

            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Shell command was interrupted.",
            ));
        }
    };

    let mut text = text.lock().map_err(lock)?.clone();

    if !status.success() {
        let status = status.code().map_or_else(|| "terminated".to_owned(), |code| code.to_string());

        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }

        text.push_str(&format!("Process exited with status {status}."));
    }

    if text.len() >= SHELL_OUTPUT_LIMIT {
        text.push_str("\n[output truncated at 16 KiB]");
    }

    Ok(text)
}

#[cfg(unix)]
struct TerminalContainment {
    process_id: u32,
}

#[cfg(unix)]
impl TerminalContainment {
    fn new(process_id: u32) -> Self {
        Self { process_id }
    }
}

#[cfg(unix)]
impl Drop for TerminalContainment {
    fn drop(&mut self) {
        if let Some(process_id) = rustix::process::Pid::from_raw(self.process_id as i32) {
            let _ = rustix::process::kill_process_group(process_id, rustix::process::Signal::KILL);
        }
    }
}

pub(super) fn strip_secrets(
    process: &mut tokio::process::Command,
    names: impl IntoIterator<Item = std::ffi::OsString>,
) {
    for name in names {
        if name.to_str().is_some_and(secret_variable) {
            process.env_remove(name);
        }
    }
}

pub(super) fn secret_variable(name: &str) -> bool {
    let name = name.to_ascii_uppercase();

    let suffix = ["_TOKEN", "_KEY", "_SECRET"].iter().any(|suffix| name.ends_with(suffix));

    crate::service::SERVICE_SECRETS.contains(&name.as_str())
        || name == "KRABB_CREDENTIALS_KEY"
        || (name.starts_with("KRABB_") && suffix)
}

async fn terminate_terminal_process(
    process_id: Option<u32>,
    child: &mut tokio::process::Child,
    #[cfg(windows)] process_job: &krabb_process::TerminalJob,
) {
    #[cfg(unix)]
    if let Some(process_id) = process_id {
        let process_id = rustix::process::Pid::from_raw(process_id as i32);

        if let Some(process_id) = process_id {
            let _ = rustix::process::kill_process_group(process_id, rustix::process::Signal::KILL);
        }
    }

    #[cfg(windows)]
    process_job.terminate();

    #[cfg(not(unix))]
    let _ = process_id;

    let _ = child.kill().await;
    let _ = child.wait().await;
}

async fn stop_terminal_readers(
    stdout_task: &mut tokio::task::JoinHandle<io::Result<()>>,
    stderr_task: &mut tokio::task::JoinHandle<io::Result<()>>,
) {
    stdout_task.abort();
    stderr_task.abort();

    let _ = stdout_task.await;
    let _ = stderr_task.await;
}

#[cfg(any(windows, test))]
fn windows_terminal_shell(
    command: &str,
    confinement: Option<&krabb_process::Confinement>,
) -> tokio::process::Command {
    let mut process = match confinement {
        Some(confinement) => tokio::process::Command::from(confinement.command("cmd.exe")),
        None => tokio::process::Command::new("cmd.exe"),
    };

    // cmd never undoes the quoting Rust adds around an argument, so the script goes as written.
    #[cfg(windows)]
    process.raw_arg(krabb_process::cmd_arguments(command));

    #[cfg(not(windows))]
    process.args(["/C", command]);

    process.env("NoDefaultCurrentDirectoryInExePath", "1");
    process
}

/// Runs a typed command through the tools plugin's `shell_run`, so it runs in the same container
/// as the model's commands. Its output arrives once the command ends, and a cancelled call
/// restarts the plugin, which removes the container.
async fn contained_command(
    state: &State,
    (client, id, grant): (&str, &str, crate::access::Grant),
    call: u64,
    command: &str,
    workspace: &Path,
    cancel: &crate::Cancellation,
) -> io::Result<String> {
    let source = crate::sharing::Principal::Client(client.into());

    let registry = crate::ToolRegistry {
        owners: BTreeMap::from([("shell_run".to_owned(), "tools".to_owned())]),
        source: Some(source.clone()),
        grant: Some(grant),
        ..crate::ToolRegistry::default()
    };

    let scope = crate::origin::scope(&source, id, id, None);
    let turn = format!("{id}:command");
    let mut failed = None;

    let run = crate::tool_with_registry(
        &state.plugins,
        &registry,
        call,
        "shell_run",
        json!({"command": command}),
        true,
        Some(workspace),
        &scope,
        id,
        &turn,
        &mut failed,
    );

    let result = tokio::select! {
        result = run => Some(result),
        _ = cancel.cancelled() => None,
    };

    registry.cleanup.finish().await.map_err(|error| io::Error::other(error.to_string()))?;

    let Some(result) = result else {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "Shell command was interrupted."));
    };

    let result = result.map_err(|error| io::Error::other(error.to_string()))?;
    let value = serde_json::from_str::<Value>(&crate::tool_result_text(&result))
        .map_err(|error| io::Error::other(error.to_string()))?;

    Ok(contained_text(&value))
}

/// A `shell_run` result as a typed command shows it: the output, then the status when it failed.
pub(super) fn contained_text(value: &Value) -> String {
    let mut text = [&value["stdout"], &value["stderr"]]
        .into_iter()
        .filter_map(Value::as_str)
        .collect::<String>();

    if value["status"] != 0 {
        let status =
            value["status"].as_i64().map_or_else(|| "terminated".into(), |code| code.to_string());

        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }

        text.push_str(&format!("Process exited with status {status}."));
    }

    if value["truncated"] == true {
        text.push_str("\n[output truncated]");
    }

    text
}

/// The sandbox a typed command under GRANT runs in: the same folders a `shell_run` call from
/// that client reaches, or none when the machine has no sandbox or the role runs unconfined.
/// A folder that cannot be resolved is an error: running unconfined instead would widen the
/// role's reach.
pub(super) fn terminal_confinement(
    state: &State,
    grant: &crate::access::Grant,
    workspace: &Path,
) -> io::Result<Option<krabb_process::Confinement>> {
    let level = crate::access::files::reach(grant);

    let home = crate::access::files::user_home();

    match krabb_process::roots(level, workspace, home.as_deref()) {
        Some(roots) if krabb_process::Mechanism::current().is_some() => {
            let hidden = crate::access::files::hidden(&state.home);

            #[cfg(windows)]
            krabb_process::sandbox_key(&crate::access::files::sandbox_key(&state.home)?);

            krabb_process::Confinement::new(&roots, &hidden).map(Some)
        }

        _ => Ok(None),
    }
}

#[cfg(windows)]
fn terminal_shell(
    command: &str,
    confinement: Option<&krabb_process::Confinement>,
) -> io::Result<tokio::process::Command> {
    Ok(windows_terminal_shell(command, confinement))
}

#[cfg(unix)]
fn terminal_shell(
    command: &str,
    confinement: Option<&krabb_process::Confinement>,
) -> io::Result<tokio::process::Command> {
    let mut process = match confinement {
        Some(confinement) => tokio::process::Command::from(confinement.command("sh")),
        None => tokio::process::Command::new("sh"),
    };

    process.args(["-c", "IFS= read -r _; eval \"$1\"", "krabb-terminal", command]);
    process.process_group(0);
    Ok(process)
}

#[cfg(not(any(unix, windows)))]
fn terminal_shell(
    _: &str,
    _: Option<&krabb_process::Confinement>,
) -> io::Result<tokio::process::Command> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Typed shell commands are unavailable on this platform.",
    ))
}

async fn stream_terminal_output<R>(
    mut stream: R,
    notices: tokio::sync::mpsc::Sender<crate::StreamNotice>,
    output: Arc<Mutex<String>>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
{
    let mut buffer = [0_u8; 4096];

    loop {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Ok(());
        }

        let chunk = String::from_utf8_lossy(&buffer[..count]);
        let text = {
            let mut output = output.lock().map_err(lock)?;
            let remaining = SHELL_OUTPUT_LIMIT.saturating_sub(output.len());
            let mut end = chunk.len().min(remaining);

            while !chunk.is_char_boundary(end) {
                end -= 1;
            }

            let text = chunk[..end].to_owned();
            output.push_str(&text);
            text
        };

        if !text.is_empty() {
            let _ = notices.send(crate::StreamNotice::Text(text)).await;
        }
    }
}

#[cfg(test)]
mod windows_terminal_environment {
    #[test]
    fn typed_cmd_never_runs_programs_from_the_current_directory() {
        let process = super::windows_terminal_shell("findstr x", None);

        let found = process.as_std().get_envs().any(|(name, value)| {
            name == "NoDefaultCurrentDirectoryInExePath" && value == Some("1".as_ref())
        });

        assert!(found);
        assert_eq!(process.as_std().get_program(), "cmd.exe");
    }
}
