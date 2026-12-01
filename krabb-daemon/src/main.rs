#![forbid(unsafe_code)]

use std::{future::Future, process::ExitCode};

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

    #[tokio::test]
    async fn returns_success_or_failure() {
        assert_eq!(super::run(async { Ok(()) }).await, std::process::ExitCode::SUCCESS);

        let error: Box<dyn std::error::Error + Send + Sync> = "failed".into();

        assert_eq!(super::run(async { Err(error) }).await, std::process::ExitCode::FAILURE);
    }
}
