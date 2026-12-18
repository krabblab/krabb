#![forbid(unsafe_code)]

use std::{ffi::OsString, future::Future, process::ExitCode};

const HELP: &str = "Runs the Krabb daemon in the foreground, for a service manager or a terminal.

Usage: krabb-daemon [OPTIONS]

Options:
  -v, --version  Print version. [alias: -V]
  -h, --help     Print help. [alias: -H]";

// A command this program confines on Windows starts through it again, before any runtime.
#[cfg(not(test))]
fn main() -> ExitCode {
    krabb_runtime::confined();
    start()
}

#[tokio::main]
#[cfg(not(test))]
async fn start() -> ExitCode {
    if let Some(code) = krabb_runtime::pdf_child() {
        return code;
    }

    if let Some(code) = arguments(std::env::args_os().nth(1)) {
        return code;
    }

    if let Err(error) = krabb_runtime::shield() {
        eprintln!("Could not protect the daemon process: {error}");
        return ExitCode::FAILURE;
    }

    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some_and(|argument| argument == "--service") {
        return run(async { krabb_runtime::service_dispatch() }).await;
    }

    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some_and(|argument| argument == "--task")
        && let Some(environment) = std::env::args_os().nth(2)
    {
        return run(krabb_runtime::logon_task(environment.into())).await;
    }

    run(krabb_runtime::daemon()).await
}

async fn run<F>(future: F) -> ExitCode
where
    F: Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>>,
{
    match future.await {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            let message = krabb_runtime::redact_diagnostic(sentence(error.to_string()));
            tracing::error!(error = %message, "Daemon failed.");
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// Answers help and version requests, and refuses other arguments, which would otherwise start
/// the daemon unnoticed. Returns None when the daemon should run.
fn arguments(first: Option<OsString>) -> Option<ExitCode> {
    let first = first?;

    match first.to_str() {
        Some("--help" | "-h" | "-H") => {
            println!("{HELP}");
            Some(ExitCode::SUCCESS)
        }

        Some("--version" | "-v" | "-V") => {
            println!("krabb-daemon {}", krabb_runtime::version_label());
            Some(ExitCode::SUCCESS)
        }

        #[cfg(windows)]
        Some("--service" | "--task") => None,

        _ => {
            eprintln!(
                "krabb-daemon takes no arguments, so {} was not used.\nRun `krabb-daemon --help` \
                 for its usage.",
                first.to_string_lossy()
            );

            Some(ExitCode::from(2))
        }
    }
}

fn sentence(value: String) -> String {
    let value = value.trim().trim_end_matches('.');

    let mut chars = value.chars();

    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Unknown error".into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_errors() {
        assert_eq!(super::sentence("daemon stopped.".into()), "Daemon stopped");
        assert_eq!(super::sentence("".into()), "Unknown error");
    }

    #[test]
    fn answers_help_and_version_and_refuses_other_arguments() {
        use std::process::ExitCode;

        assert_eq!(super::arguments(None), None);
        assert_eq!(super::arguments(Some("--help".into())), Some(ExitCode::SUCCESS));
        assert_eq!(super::arguments(Some("-H".into())), Some(ExitCode::SUCCESS));
        assert_eq!(super::arguments(Some("-v".into())), Some(ExitCode::SUCCESS));
        assert_eq!(super::arguments(Some("-V".into())), Some(ExitCode::SUCCESS));
        assert_eq!(super::arguments(Some("--start".into())), Some(ExitCode::from(2)));
    }

    #[tokio::test]
    async fn returns_success_or_failure() {
        assert_eq!(super::run(async { Ok(()) }).await, std::process::ExitCode::SUCCESS);

        let error: Box<dyn std::error::Error + Send + Sync> = "failed".into();

        assert_eq!(super::run(async { Err(error) }).await, std::process::ExitCode::FAILURE);
    }
}
