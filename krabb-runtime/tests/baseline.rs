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
    let scale = if output.is_some() { workload::Scale::REFERENCE } else { workload::Scale::SMOKE };

    let report = workload::run(scale).await;

    println!("ok\n\n{}", report.summary());

    if let Some(path) = output {
        std::fs::write(&path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        println!("Report written to {}", std::path::Path::new(&path).display());
    }

    ExitCode::SUCCESS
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
