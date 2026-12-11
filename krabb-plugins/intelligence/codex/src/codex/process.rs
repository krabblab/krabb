//! Spawns the Codex binary, checks its version, and validates its replies and workspace.

use super::*;

pub(super) async fn check_version(
    binary: &std::ffi::OsStr,
    home: Option<&std::path::Path>,
) -> krabb_core::Result<()> {
    let mut command = Command::new(binary);

    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    if let Some(path) = home {
        command.env("CODEX_HOME", path);
    }

    let output = timeout(Duration::from_secs(3), executable_output(&mut command))
        .await
        .map_err(|_| denied("Codex version check timed out."))?
        .map_err(|error| {
            denied(&format!(
                "Codex CLI could not be started ({error}), so install it with `codex` on PATH or set KRABB_CODEX_BINARY."
            ))
        })?;

    let version = String::from_utf8_lossy(&output.stdout);

    if !version_reported(output.status.success(), &version) {
        return Err(denied(
            "Codex CLI could not report its version, so reinstall it from the official setup guide or set KRABB_CODEX_BINARY.",
        ));
    }

    Ok(())
}

/// Starts COMMAND, trying again for a moment while an update still writes the program.
pub(super) async fn spawn(command: &mut Command) -> std::io::Result<tokio::process::Child> {
    for attempt in 0..3 {
        match command.spawn() {
            Err(error) if attempt < 2 && krabb_process::busy(&error) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            result => return result,
        }
    }

    unreachable!()
}

async fn executable_output(command: &mut Command) -> std::io::Result<std::process::Output> {
    #[cfg(windows)]
    command.creation_flags(krabb_process::CREATE_SUSPENDED);

    let child = spawn(command).await?;

    // An npm install runs Codex as node under cmd.exe; if a timeout cuts the wait short, the
    // job ends both.
    #[cfg(windows)]
    let _tree = krabb_process::contain(child.id())?;

    child.wait_with_output().await
}

/// The Codex CLI to run. An npm install leaves only `codex.cmd` on Windows, which a bare
/// name does not start.
pub(super) fn binary() -> OsString {
    std::env::var_os("KRABB_CODEX_BINARY")
        .unwrap_or_else(|| krabb_process::program("codex").into_os_string())
}

pub(super) fn codex_home() -> Option<PathBuf> {
    std::env::var_os("KRABB_CODEX_HOME").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".codex"))
    })
}

pub(super) fn denied(message: &str) -> krabb_core::Error {
    krabb_core::Error::Denied(message.into())
}

pub(super) fn app_server_error(value: &Value) -> String {
    let message = value
        .pointer("/params/error/message")
        .or_else(|| value.pointer("/params/message"))
        .or_else(|| value.pointer("/message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty());

    let Some(message) = message else {
        return "Codex app-server reported an error.".into();
    };

    let message = message
        .chars()
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let message = message.chars().take(300).collect::<String>();

    format!("Codex app-server error: {message}")
}

pub(super) fn version_reported(success: bool, value: &str) -> bool {
    success && !value.trim().is_empty()
}

pub(super) fn valid_rpc(value: &Value) -> bool {
    value.get("jsonrpc").is_none_or(|version| version == "2.0")
}

pub(super) fn workspace(value: Option<&str>) -> krabb_core::Result<PathBuf> {
    let path = value
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("KRABB_ROOT").map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok())
        .ok_or_else(|| denied("A Krabb workspace is required for Codex."))?;

    let path = path
        .canonicalize()
        .map_err(|_| denied("The configured Codex workspace is unavailable."))?;

    if !path.is_dir() {
        return Err(denied("The configured Codex workspace is not a directory."));
    }

    Ok(path)
}
