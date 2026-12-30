//! Spawns child processes, bounds their output, and stops their process groups.

use super::*;

/// Which processes a timeout or cancellation stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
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

pub(super) async fn capture(
    mut command: Command,
    input: Option<&[u8]>,
    group: Group,
    limit: Duration,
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

        let written = match pipe.write_all(input).await {
            Ok(()) => pipe.shutdown().await,
            Err(error) => Err(error),
        };

        drop(pipe);

        // A program may exit before reading all its input, as `git apply` does on a patch it
        // refuses; its status and error text then say why, which a closed pipe does not.
        if let Err(error) = written
            && error.kind() != std::io::ErrorKind::BrokenPipe
        {
            return Err(error);
        }
    }

    let stdout = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stdout.")
    })?;

    let stderr = child.stderr.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stderr.")
    })?;

    let result = timeout(limit, async {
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

pub(super) async fn spawn(command: &mut Command) -> std::io::Result<tokio::process::Child> {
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

pub(super) async fn limited<R: AsyncRead + Unpin>(mut input: R) -> std::io::Result<Vec<u8>> {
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
pub(super) const CLEANUP: Duration = Duration::from_millis(100);

/// An interrupted elevated command's root processes ignore Krabb's KILL, but sudo passes TERM
/// on to them, so they get longer to stop on their own.
pub(super) const ELEVATED_GRACE: Duration = Duration::from_secs(5);

/// Stops CHILD and, with GROUP, its process group: TERM, then KILL after GRACE.
pub(super) async fn stop(child: &mut Child, process_id: Option<u32>, group: bool, grace: Duration) {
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
pub(super) fn external_group(id: u32) -> Option<Pid> {
    let group = Pid::from_raw(i32::try_from(id).ok()?)?;

    (group != getpgrp()).then_some(group)
}

#[cfg(unix)]
pub(super) fn kill_group(group: Pid, signal: Signal) {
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
