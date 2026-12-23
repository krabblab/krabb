#![forbid(unsafe_code)]

use std::{future::Future, process::ExitCode};

#[cfg(test)]
use krabb_runtime as _;

// A command this program confines or elevates on Windows starts through it again, before any
// runtime.
#[cfg(not(test))]
fn main() -> ExitCode {
    quiet_pipes();
    krabb_runtime::confined();
    krabb_runtime::elevation();
    start()
}

/// What a shell reports for a program that a closed pipe stopped.
#[cfg(not(test))]
const CLOSED_PIPE: i32 = 141;

/// Ends quietly when the reader of the output goes away, as in `krabb status | head`. Printing
/// panics then, which would show a crash for something normal.
#[cfg(not(test))]
fn quiet_pipes() {
    let report = std::panic::take_hook();

    std::panic::set_hook(Box::new(move |panic| {
        if panic.payload().downcast_ref::<String>().is_some_and(|text| closed_pipe(text)) {
            std::process::exit(CLOSED_PIPE);
        }

        report(panic);
    }));
}

/// Whether TEXT is how the standard library reports printing to a closed pipe, by the error
/// numbers of Unix and Windows, since the words follow the system's language.
fn closed_pipe(text: &str) -> bool {
    text.starts_with("failed printing to std")
        && ["(os error 32)", "(os error 109)", "(os error 232)"]
            .iter()
            .any(|code| text.ends_with(code))
}

#[tokio::main]
#[cfg(not(test))]
async fn start() -> ExitCode {
    if let Some(code) = krabb_runtime::pdf_child() {
        return code;
    }

    run(krabb_runtime::cli()).await
}

async fn run<F>(future: F) -> ExitCode
where
    F: Future<Output = ExitCode>,
{
    future.await
}

#[cfg(test)]
mod tests {
    use super::{closed_pipe, run};

    #[tokio::test]
    async fn returns_the_cli_exit_code() {
        assert_eq!(
            run(async { std::process::ExitCode::SUCCESS }).await,
            std::process::ExitCode::SUCCESS
        );

        assert_eq!(
            run(async { std::process::ExitCode::FAILURE }).await,
            std::process::ExitCode::FAILURE
        );
    }

    #[test]
    fn only_printing_to_a_closed_pipe_ends_quietly() {
        assert!(closed_pipe("failed printing to stdout: Broken pipe (os error 32)"));
        assert!(closed_pipe("failed printing to stderr: The pipe is being closed. (os error 232)"));

        assert!(!closed_pipe("failed printing to stdout: No space left on device (os error 28)"));
        assert!(!closed_pipe("called `Option::unwrap()` on a `None` value"));
    }
}
