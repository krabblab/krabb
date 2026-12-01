#![forbid(unsafe_code)]

/// Windows gives the main thread 1 MiB of stack, which the plugin's futures outgrow, so they
/// run on a worker thread with room to spare, as the tools plugin does.
fn main() -> std::process::ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,

        Err(error) => {
            eprintln!("Could not start the runner plugin runtime: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        match tokio::spawn(krabb_log::run_plugin("runner", krabb_plugin_runner::serve())).await {
            Ok(code) => code,

            Err(error) => {
                eprintln!("The runner plugin task failed: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    })
}
