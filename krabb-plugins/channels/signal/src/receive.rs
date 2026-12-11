//! Receives Signal messages through signal-cli and spools them across restarts.

use super::*;

pub(super) async fn poll(account: &str) -> krabb_core::Result<Value> {
    let command = std::env::var("KRABB_SIGNAL_COMMAND").unwrap_or_else(|_| "signal-cli".into());

    let path = receive_spool_path().ok_or_else(|| {
        krabb_core::Error::Denied("KRABB_HOME is required for the Signal receive spool.".into())
    })?;

    let values = if let Some(values) = load_or_clear_receive_spool(&path)? {
        values
    } else {
        receive_to_spool(account, &command, &[], &path).await?;
        load_receive_spool(&path)?
            .ok_or_else(|| krabb_core::Error::Denied("Signal receive spool disappeared.".into()))?
    };

    let events = values.iter().filter_map(normalize).collect::<Vec<_>>();

    Ok(json!({"events": events}))
}

#[cfg(all(test, unix))]
pub(super) async fn poll_with(
    account: &str,
    command: &str,
    prefix: &[String],
) -> krabb_core::Result<Value> {
    let args = receive_args(account, prefix);
    let values = run_jsonl_with(command, &args).await?;
    let events = values.iter().filter_map(normalize).collect::<Vec<_>>();

    Ok(json!({"events": events}))
}

pub(super) fn receive_args(account: &str, prefix: &[String]) -> Vec<String> {
    let mut args = prefix.to_vec();

    args.extend([
        "-a".into(),
        account.into(),
        "--output".into(),
        "json".into(),
        "receive".into(),
        "--ignore-attachments".into(),
        "--max-messages".into(),
        RECEIVE_LIMIT.to_string(),
    ]);
    args
}

fn receive_temp_path(path: &Path) -> PathBuf {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |value| value.as_nanos());

    path.with_file_name(format!(".signal-receive.jsonl.tmp-{nonce}"))
}

#[cfg_attr(test, allow(dead_code))]
pub(super) async fn receive_to_spool(
    account: &str,
    command: &str,
    prefix: &[String],
    path: &Path,
) -> krabb_core::Result<()> {
    let Some(parent) = path.parent() else {
        return Err(krabb_core::Error::Denied("Signal receive spool path is invalid.".into()));
    };

    fs::create_dir_all(parent).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal receive spool directory failed: {error}."))
    })?;

    if matches!(fs::symlink_metadata(path), Ok(metadata) if metadata.file_type().is_symlink()) {
        return Err(krabb_core::Error::Denied(
            "Signal receive spool cannot be a symbolic link.".into(),
        ));
    }

    let temporary = receive_temp_path(path);

    let file =
        OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|error| {
            krabb_core::Error::Denied(format!(
                "Signal receive spool temporary file could not be opened: {error}."
            ))
        })?;

    krabb_file::private(&temporary).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        krabb_core::Error::Denied(format!(
            "Signal receive spool temporary file could not be protected: {error}."
        ))
    })?;

    let mut child = match Command::new(krabb_process::program(command))
        .args(receive_args(account, prefix))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,

        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(krabb_core::Error::Denied(format!("signal-cli failed: {error}.")));
        }
    };

    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,

        None => {
            terminate_child(&mut child).await;
            let _ = fs::remove_file(&temporary);
            return Err(krabb_core::Error::Denied("Signal receive stdout was unavailable.".into()));
        }
    };

    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,

        None => {
            terminate_child(&mut child).await;
            let _ = fs::remove_file(&temporary);
            return Err(krabb_core::Error::Denied("Signal receive stderr was unavailable.".into()));
        }
    };

    let spool = tokio::fs::File::from_std(file);

    let output = match tokio::time::timeout(
        Duration::from_secs(45),
        receive_output(&mut child, stdout, stderr, spool),
    )
    .await
    {
        Ok(Ok(output)) => output,

        Ok(Err(error)) => {
            terminate_child(&mut child).await;
            let _ = fs::remove_file(&temporary);
            return Err(signal_error(error));
        }

        Err(_) => {
            terminate_child(&mut child).await;
            let _ = fs::remove_file(&temporary);
            return Err(krabb_core::Error::Denied("signal-cli timed out.".into()));
        }
    };

    OpenOptions::new().write(true).open(&temporary).and_then(|file| file.sync_all()).map_err(
        |error| {
            let _ = fs::remove_file(&temporary);
            krabb_core::Error::Denied(format!("Signal receive spool could not be synced: {error}."))
        },
    )?;

    if output.stderr.len() > OUTPUT_LIMIT {
        let _ = fs::remove_file(&temporary);

        return Err(krabb_core::Error::Denied("signal-cli output exceeded the limit.".into()));
    }

    if !output.status.success() {
        let _ = fs::remove_file(&temporary);

        return Err(krabb_core::Error::Denied(format!(
            "signal-cli exited unsuccessfully (code {:?}).",
            output.status.code()
        )));
    }

    let metadata = fs::metadata(&temporary).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        krabb_core::Error::Denied(format!(
            "Signal receive spool temporary file could not be inspected: {error}."
        ))
    })?;

    if metadata.len() > OUTPUT_LIMIT as u64 {
        let _ = fs::remove_file(&temporary);

        return Err(krabb_core::Error::Denied("signal-cli output exceeded the limit.".into()));
    }

    if let Err(error) = load_receive_spool(&temporary) {
        let _ = fs::remove_file(&temporary);

        return Err(error);
    }

    let bytes = match fs::read(&temporary) {
        Ok(bytes) => bytes,

        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(krabb_core::Error::Denied(format!(
                "Signal receive spool could not be read: {error}."
            )));
        }
    };

    if let Err(error) = krabb_file::save(path, bytes) {
        let _ = fs::remove_file(&temporary);

        return Err(krabb_core::Error::Denied(format!(
            "Signal receive spool could not be installed: {error}."
        )));
    }

    let _ = fs::remove_file(&temporary);

    Ok(())
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn load_receive_spool(path: &Path) -> krabb_core::Result<Option<Vec<Value>>> {
    let Some(bytes) = krabb_file::load(path, OUTPUT_LIMIT as u64).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal receive spool could not be loaded: {error}."))
    })?
    else {
        return Ok(None);
    };

    let text = String::from_utf8(bytes)
        .map_err(|_| krabb_core::Error::Denied("Signal receive spool was invalid UTF-8.".into()))?;

    parse_jsonl(&text).map(Some)
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn clear_receive_spool() -> krabb_core::Result<()> {
    let Some(path) = receive_spool_path() else {
        return Ok(());
    };

    clear_receive_spool_at(&path)
}

fn clear_receive_spool_at(path: &Path) -> krabb_core::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(krabb_core::Error::Denied(format!(
            "Signal receive spool could not be removed: {error}."
        ))),
    }
}

pub(super) fn load_or_clear_receive_spool(path: &Path) -> krabb_core::Result<Option<Vec<Value>>> {
    match load_receive_spool(path) {
        Ok(values) => Ok(values),

        Err(_) => {
            clear_receive_spool_at(path)?;
            Ok(None)
        }
    }
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn clear_redundant_receive_spool(inbox: &Inbox) -> krabb_core::Result<()> {
    let Some(path) = receive_spool_path() else {
        return Ok(());
    };

    let Some(values) = load_or_clear_receive_spool(&path)? else {
        return Ok(());
    };

    let events = values.iter().filter_map(normalize).collect::<Vec<_>>();

    if events.iter().all(|event| {
        event["id"].as_str().is_some_and(|id| {
            inbox.pending.iter().any(|pending| pending.event["id"].as_str() == Some(id))
        })
    }) {
        clear_receive_spool()?;
    }

    Ok(())
}

#[cfg(all(test, unix))]
async fn run_jsonl_with(command: &str, args: &[String]) -> krabb_core::Result<Vec<Value>> {
    let output = command_output(command, args, None, OUTPUT_LIMIT, OUTPUT_LIMIT)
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

    parse_jsonl(&text)
}

fn parse_jsonl(text: &str) -> krabb_core::Result<Vec<Value>> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).map_err(|_| {
                krabb_core::Error::Denied("signal-cli JSONL output was invalid.".into())
            })
        })
        .try_fold(Vec::new(), |mut values, value| {
            match value? {
                Value::Array(items) => values.extend(items),
                value => values.push(value),
            }

            Ok(values)
        })
}
