//! Runs signal-cli with bounded output and maps its failures to plugin errors.

use super::*;

/// Confirms signal-cli runs and has the configured account registered, without sending.
pub(super) async fn check(account: &str) -> krabb_core::Result<Value> {
    let command = std::env::var("KRABB_SIGNAL_COMMAND").unwrap_or_else(|_| "signal-cli".into());

    check_with(account, &command).await
}

pub(super) async fn check_with(account: &str, command: &str) -> krabb_core::Result<Value> {
    let args = ["-o", "json", "listAccounts"].map(str::to_owned);
    let accounts = run_with(command, &args).await?;

    let listed = accounts
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| entry["number"].as_str() == Some(account));

    if !listed {
        return Err(krabb_core::Error::Denied(
            "signal-cli has no account matching KRABB_SIGNAL_ACCOUNT.\nLink or register it \
             with signal-cli, then run `krabb plugin check signal`."
                .into(),
        ));
    }

    Ok(json!({}))
}

pub(super) async fn run_with(command: &str, args: &[String]) -> krabb_core::Result<Value> {
    run_input(command, args, None).await
}

/// Runs signal-cli with INPUT, when given, on its standard input.
pub(super) async fn run_input(
    command: &str,
    args: &[String],
    input: Option<&str>,
) -> krabb_core::Result<Value> {
    let output = command_output(command, args, input, OUTPUT_LIMIT, OUTPUT_LIMIT)
        .await
        .map_err(signal_error)?;

    if output.stdout.len() > OUTPUT_LIMIT || output.stderr.len() > OUTPUT_LIMIT {
        return Err(krabb_core::Error::Denied("signal-cli output exceeded the limit.".into()));
    }

    if !output.status.success() {
        return Err(krabb_core::Error::Denied(format!(
            "signal-cli exited unsuccessfully (code {:?}).",
            output.status.code()
        )));
    }

    let text = String::from_utf8(output.stdout)
        .map_err(|_| krabb_core::Error::Denied("signal-cli output was invalid UTF-8.".into()))?;

    Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({"output": text})))
}

pub(super) async fn command_output(
    command: &str,
    args: &[String],
    input: Option<&str>,
    stdout_limit: usize,
    stderr_limit: usize,
) -> io::Result<Output> {
    // signal-cli ships on Windows only as `signal-cli.bat`, which a bare name does not start.
    let mut child = Command::new(krabb_process::program(command))
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;

    if let Some(input) = input {
        let mut stdin = child.stdin.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "signal-cli stdin was unavailable.")
        })?;

        // Closing the input once written lets signal-cli know the message is complete. A program
        // that ends before reading it is judged by its exit and output below, not by the write.
        match stdin.write_all(input.as_bytes()).await {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => return Err(error),
            _ => drop(stdin),
        }
    }

    let mut stdout = child.stdout.take().ok_or_else(|| {
        io::Error::new(io::ErrorKind::BrokenPipe, "signal-cli stdout was unavailable.")
    })?;

    let mut stderr = child.stderr.take().ok_or_else(|| {
        io::Error::new(io::ErrorKind::BrokenPipe, "signal-cli stderr was unavailable.")
    })?;

    let result = tokio::time::timeout(
        Duration::from_secs(45),
        capture_output(&mut child, &mut stdout, &mut stderr, stdout_limit, stderr_limit),
    )
    .await;

    match result {
        Ok(Ok(output)) => Ok(output),

        Ok(Err(error)) => {
            terminate_child(&mut child).await;
            Err(error)
        }

        Err(_) => {
            terminate_child(&mut child).await;
            Err(io::Error::new(io::ErrorKind::TimedOut, "signal-cli timed out."))
        }
    }
}

async fn read_output(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    limit: usize,
) -> io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(limit);
    let mut buffer = [0_u8; 8192];

    loop {
        let remaining = limit.saturating_sub(output.len());
        let read_limit = buffer.len().min(remaining.saturating_add(1));
        let count = reader.read(&mut buffer[..read_limit]).await?;

        if count == 0 {
            return Ok(output);
        }

        if count > remaining {
            return Err(output_limit_error());
        }

        output.extend_from_slice(&buffer[..count]);
    }
}

fn output_limit_error() -> io::Error {
    io::Error::new(ErrorKind::FileTooLarge, "signal-cli output exceeded the limit.")
}

async fn capture_output(
    child: &mut Child,
    stdout: &mut (impl AsyncRead + Unpin),
    stderr: &mut (impl AsyncRead + Unpin),
    stdout_limit: usize,
    stderr_limit: usize,
) -> io::Result<Output> {
    let stdout = read_output(stdout, stdout_limit);
    let stderr = read_output(stderr, stderr_limit);

    tokio::pin!(stdout);
    tokio::pin!(stderr);

    let (stdout, stderr) = tokio::select! {
        result = &mut stdout => {
            let stdout = result?;
            let stderr = stderr.await?;
            (stdout, stderr)
        }

        result = &mut stderr => {
            let stderr = result?;
            let stdout = stdout.await?;
            (stdout, stderr)
        }
    };

    let status = child.wait().await?;

    Ok(Output { status, stdout, stderr })
}

async fn stream_output(
    reader: &mut (impl AsyncRead + Unpin),
    mut writer: impl AsyncWrite + Unpin,
    limit: usize,
) -> io::Result<()> {
    let mut written = 0;
    let mut buffer = [0_u8; 8192];

    loop {
        let remaining = limit.saturating_sub(written);
        let read_limit = buffer.len().min(remaining.saturating_add(1));
        let count = reader.read(&mut buffer[..read_limit]).await?;

        if count == 0 {
            writer.flush().await?;
            return Ok(());
        }

        if count > remaining {
            return Err(output_limit_error());
        }

        writer.write_all(&buffer[..count]).await?;
        written += count;
    }
}

pub(super) async fn receive_output(
    child: &mut Child,
    stdout: impl AsyncRead + Unpin,
    stderr: impl AsyncRead + Unpin,
    spool: impl AsyncWrite + Unpin,
) -> io::Result<Output> {
    let mut stdout = stdout;
    let mut stderr = stderr;
    let stdout = stream_output(&mut stdout, spool, OUTPUT_LIMIT);
    let stderr = read_output(&mut stderr, OUTPUT_LIMIT);

    tokio::pin!(stdout);
    tokio::pin!(stderr);

    let stderr = tokio::select! {
        result = &mut stdout => {
            result?;
            stderr.await?
        }

        result = &mut stderr => {
            let stderr = result?;
            stdout.await?;
            stderr
        }
    };

    let status = child.wait().await?;

    Ok(Output { status, stdout: Vec::new(), stderr })
}

pub(super) async fn terminate_child(child: &mut Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

pub(super) fn signal_error(error: io::Error) -> krabb_core::Error {
    match error.kind() {
        io::ErrorKind::TimedOut => krabb_core::Error::Denied("signal-cli timed out.".into()),

        ErrorKind::FileTooLarge => {
            krabb_core::Error::Denied("signal-cli output exceeded the limit.".into())
        }

        _ => krabb_core::Error::Denied(format!("signal-cli failed: {error}.")),
    }
}
