//! Starts the Krabb daemon for the Windows logon task. It is a windowless program, so signing in
//! opens no console, and it gives the daemon a hidden console that its plugins share.

#![cfg_attr(windows, windows_subsystem = "windows")]
#![forbid(unsafe_code)]

use std::{ffi::OsString, process::ExitCode};

#[cfg(windows)]
#[tokio::main]
async fn main() -> ExitCode {
    let Some(saved) = settings(std::env::args_os().skip(1)) else {
        return ExitCode::from(2);
    };

    if krabb_runtime::shield().is_err() {
        return ExitCode::FAILURE;
    }

    // A windowless program has nowhere to print, and Task Scheduler records the exit code.
    match krabb_runtime::logon_task(saved.into()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    let _ = settings(std::env::args_os().skip(1));

    eprintln!(
        "krabb-launcher starts Krabb for the Windows logon task, so it runs only on Windows."
    );

    ExitCode::from(2)
}

/// The task's settings file in ARGUMENTS, which are exactly `--task <settings>`.
fn settings(mut arguments: impl Iterator<Item = OsString>) -> Option<OsString> {
    let flag = arguments.next()?;
    let saved = arguments.next()?;

    (flag == "--task" && arguments.next().is_none()).then_some(saved)
}

#[cfg(test)]
mod tests {
    use super::settings;

    #[test]
    fn takes_only_a_task_settings_file() {
        let parse = |values: &[&str]| settings(values.iter().map(Into::into));

        assert_eq!(
            parse(&["--task", "C:\\a b\\service-environment.json"]),
            Some("C:\\a b\\service-environment.json".into())
        );

        assert_eq!(parse(&["--task"]), None);
        assert_eq!(parse(&["--help"]), None);
        assert_eq!(parse(&["--task", "a", "b"]), None);
        assert_eq!(parse(&[]), None);
    }
}
