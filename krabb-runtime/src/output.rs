//! Runs host commands and collects their bounded output and staging size.

use super::*;

pub(crate) fn git_command() -> std::process::Command {
    let mut command = std::process::Command::new("git");

    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(variable);
    }

    command
}

pub(crate) fn command_output(
    command: &mut std::process::Command,
) -> std::io::Result<std::process::Output> {
    command_output_limited(command, None, u64::MAX)
}

pub(crate) fn command_output_limited(
    command: &mut std::process::Command,
    root: Option<&Path>,
    limit: u64,
) -> std::io::Result<std::process::Output> {
    command_output_from(command, Stdio::null(), root, limit)
}

/// Like [`command_output_limited`], for a command that reads INPUT.
pub(crate) fn command_output_from(
    command: &mut std::process::Command,
    input: Stdio,
    root: Option<&Path>,
    limit: u64,
) -> std::io::Result<std::process::Output> {
    command.stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stdout.")
    })?;

    let stderr = child.stderr.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stderr.")
    })?;

    let (output_tx, output_rx) = std::sync::mpsc::channel();
    let (error_tx, error_rx) = std::sync::mpsc::channel();
    let _output_thread = thread::spawn(move || {
        let _ = output_tx.send(read_output(stdout));
    });

    let _error_thread = thread::spawn(move || {
        let _ = error_tx.send(read_output(stderr));
    });

    let deadline = Instant::now() + COMMAND_TIME;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }

        if let Some(root) = root {
            let size = match staging_size(root) {
                Ok(size) => size,

                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            };

            if size > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::FileTooLarge,
                    "Process staging exceeds the size limit.",
                ));
            }
        }

        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Process exceeded the execution time limit.",
            ));
        }

        thread::sleep(Duration::from_millis(25));
    };

    if let Some(root) = root
        && staging_size(root)? > limit
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "Process staging exceeds the size limit.",
        ));
    }

    let stdout = output_rx.recv_timeout(Duration::from_secs(1)).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::TimedOut, "Process output did not close.")
    })??;

    let stderr = error_rx.recv_timeout(Duration::from_secs(1)).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::TimedOut, "Process error output did not close.")
    })??;

    Ok(std::process::Output { status, stdout, stderr })
}

/// Bytes under ROOT: a directory a process fills, or the single file it writes, which is 0 until
/// the process creates it.
pub(crate) fn staging_size(root: &Path) -> std::io::Result<u64> {
    match std::fs::symlink_metadata(root) {
        Ok(metadata) if !metadata.is_dir() => return Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),

        Ok(_) => {}
    }

    let mut size = 0_u64;

    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };

        size = size.saturating_add(if metadata.is_dir() {
            match staging_size(&path) {
                Ok(size) => size,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
                Err(error) => return Err(error),
            }
        } else {
            metadata.len()
        });
    }

    Ok(size)
}

pub(crate) fn read_output(input: impl Read) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    input.take((COMMAND_OUTPUT + 1) as u64).read_to_end(&mut output)?;

    if output.len() > COMMAND_OUTPUT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "Process output exceeds the size limit.",
        ));
    }

    Ok(output)
}
