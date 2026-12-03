#![forbid(unsafe_code)]

//! The `api` plugin: Krabb's named agents over plain HTTP, in a native shape and in the
//! OpenAI-compatible one, for services, scripts, and devices.

mod host;
mod http;
mod limit;
mod native;
mod openai;
mod serve;
mod task;

use std::time::Duration;

use krabb_core::{
    plugin::{Emitter, serve_events_concurrent},
    types::{Capability, CommandSpec, Hello, Protocol, Request, Response},
};

use serde_json::{Value, json};

/// Windows gives the main thread 1 MiB of stack, which the plugin's futures outgrow, so they
/// run on a worker thread with room to spare, as the other server plugins do.
fn main() -> std::process::ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,

        Err(error) => {
            eprintln!("Could not start the API plugin runtime: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        match tokio::spawn(krabb_log::run_plugin("api", plugin_main())).await {
            Ok(code) => code,

            Err(error) => {
                eprintln!("The API plugin task failed: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    })
}

async fn plugin_main() -> krabb_core::Result<()> {
    serve_events_concurrent(hello(), |request, emitter| async move { call(request, emitter).await })
        .await
}

fn hello() -> Hello {
    Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: "api".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities: vec![Capability::Client],
        commands: vec![CommandSpec {
            name: "api".into(),
            description: "Serve Krabb's named agents over HTTP, natively and in the OpenAI shape."
                .into(),
            interactive: false,
        }],
    }
}

async fn call(request: Request, mut emitter: Emitter) -> krabb_core::Result<Option<Response>> {
    let Request::Call { id, method, params, .. } = request else {
        return Ok(None);
    };

    let result = match method.as_str() {
        "command" if params["name"] == "api" => serve::run(&params, &mut emitter).await?,
        _ => return Ok(None),
    };

    Ok(Some(Response::ok(id, result)))
}

fn denied(message: impl Into<String>) -> krabb_core::Error {
    krabb_core::Error::Denied(message.into())
}
