#![forbid(unsafe_code)]

#[path = "baseline/fixture.rs"]
mod fixture;
#[path = "baseline/model.rs"]
mod model;
#[path = "baseline/process.rs"]
mod process;
#[path = "baseline/report.rs"]
mod report;
#[path = "baseline/workload.rs"]
mod workload;

use std::process::ExitCode;

const TEST: &str = "baseline::reference_load";

/// Names the file the full reference run writes its report to; unset, a short run checks the
/// harness instead.
const OUTPUT: &str = "KRABB_BASELINE";

/// The OpenAI-compatible base URL of a local model, such as `http://127.0.0.1:11434/v1`; set,
/// the run is a soak against that model instead.
const SOAK: &str = "KRABB_SOAK_MODEL";

#[tokio::main(worker_threads = 2)]
async fn main() -> ExitCode {
    let executable = std::env::current_exe().unwrap();

    let role = match executable.file_stem().and_then(|name| name.to_str()) {
        Some("krabb-plugin-fixture") => Some("fixture".to_owned()),
        _ => std::env::var("KRABB_BASELINE_ROLE").ok(),
    };

    match role.as_deref() {
        Some("fixture") => return krabb_log::run_plugin("fixture", model::serve()).await,

        Some("cli") => return krabb_runtime::cli().await,

        Some("host") => {
            krabb_runtime::daemon().await.unwrap();
            return ExitCode::SUCCESS;
        }

        _ => {}
    }

    let args = std::env::args().skip(1).collect::<Vec<_>>();

    if args.iter().any(|arg| arg == "--list") {
        println!("{TEST}: test");
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|arg| arg == "--ignored") || !selected(&args) {
        return ExitCode::SUCCESS;
    }

    print!("test {TEST} ... ");

    let output = std::env::var_os(OUTPUT);

    let scale = match soak() {
        Some(scale) => scale,
        None if output.is_some() => workload::Scale::REFERENCE,
        None => workload::Scale::SMOKE,
    };

    let report = workload::run(scale).await;

    println!("ok\n\n{}", report.summary());

    if let Some(path) = output {
        std::fs::write(&path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        println!("Report written to {}", std::path::Path::new(&path).display());
    }

    ExitCode::SUCCESS
}

/// The soak the environment asks for, never on CI, where a local model would make the run slow
/// and its numbers meaningless.
fn soak() -> Option<workload::Scale> {
    let url = std::env::var(SOAK).ok()?;

    assert!(std::env::var_os("CI").is_none(), "The soak runs only outside CI.");

    let model = std::env::var("KRABB_SOAK_MODEL_NAME")
        .unwrap_or_else(|_| panic!("Set KRABB_SOAK_MODEL_NAME to the local model's name."));

    let minutes = std::env::var("KRABB_SOAK_MINUTES").map_or(30, |minutes| {
        minutes.parse().expect("KRABB_SOAK_MINUTES must be a whole number of minutes.")
    });

    Some(workload::Scale::soak(fixture::Local { url, model }, minutes))
}

/// Whether libtest-style ARGS select the test, so `cargo test <filter>` behaves as usual.
fn selected(args: &[String]) -> bool {
    let exact = args.iter().any(|arg| arg == "--exact");
    let matches = |filter: &str| if exact { TEST == filter } else { TEST.contains(filter) };

    let mut filters = Vec::new();
    let mut skips = Vec::new();
    let mut options = args.iter();

    while let Some(arg) = options.next() {
        if arg == "--skip" {
            skips.extend(options.next());
        } else if matches!(arg.as_str(), "--test-threads" | "--format" | "--color") {
            options.next();
        } else if !arg.starts_with('-') {
            filters.push(arg);
        }
    }

    (filters.is_empty() || filters.iter().any(|filter| matches(filter)))
        && !skips.iter().any(|skip| matches(skip))
}
