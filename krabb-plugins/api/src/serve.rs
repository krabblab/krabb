//! `krabb api serve`: the HTTP server, its options and limits, and the routes.

use super::*;

use crate::{
    http::{Fault, Incoming},
    limit::Limiter,
};

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
};

const DEFAULT_LISTEN: &str = "127.0.0.1:8790";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTIONS: usize = 64;

/// The most requests waiting on a reply at once, below CONNECTIONS so quick routes stay open.
const WAITS: usize = 16;

/// Beyond the reply wait, the time a request may take to arrive and its answer to be written.
const MARGIN: Duration = Duration::from_secs(30);

const RATE: (&str, u64, u64) = ("KRABB_API_RATE", 60, 10_000);
const WAIT: (&str, u64, u64) = ("KRABB_API_WAIT", 300, 3_600);

/// What every request shares: the host, how long a reply may take, and the limits.
pub(crate) struct Context {
    pub emitter: Emitter,
    pub wait: Duration,
    pub limiter: Limiter,
    pub waits: Arc<Semaphore>,
}

impl Context {
    pub fn new(emitter: Emitter, wait: Duration, rate: u32) -> Self {
        Self { emitter, wait, limiter: Limiter::new(rate), waits: Arc::new(Semaphore::new(WAITS)) }
    }

    /// A slot for a request that waits on a reply, or why there is none.
    pub fn waiting(&self) -> Result<OwnedSemaphorePermit, Fault> {
        Arc::clone(&self.waits)
            .try_acquire_owned()
            .map_err(|_| Fault::new(503, "Too many replies are being waited on. Try again soon."))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    listen: String,
    public: bool,
}

pub(crate) async fn run(params: &Value, emitter: &mut Emitter) -> krabb_core::Result<Value> {
    let args = params["args"].as_array().cloned().unwrap_or_default();
    let args = args.iter().filter_map(Value::as_str).collect::<Vec<_>>();
    let options = options(&args)?;
    let address = address(&options)?;

    let wait = Duration::from_secs(setting(WAIT)?);
    let rate = u32::try_from(setting(RATE)?).unwrap_or(u32::MAX);
    let context = Context::new(emitter.clone(), wait, rate);

    let listener = TcpListener::bind(address).await.map_err(|error| {
        denied(format!(
            "The API could not listen on {address}: {error}.\nChoose another address with \
             --listen"
        ))
    })?;

    let bound = listener.local_addr()?;

    emitter
        .event(json!({"kind": "text", "text": format!(
            "✓ Started the Krabb API on http://{bound}/v1.\nGive each client a key with `krabb \
             client token <id>` and its agents with `krabb config set clients.<id>.agents`.\n"
        )}))
        .await?;

    tokio::select! {
        () = listen(listener, Arc::new(context)) => {}

        () = emitter.closed() => {}
    }

    Ok(json!({"stopped": true}))
}

fn usage() -> krabb_core::Error {
    denied(format!(
        "That is not a way to serve the API.\nRun `krabb api serve`, or `krabb api serve --listen \
         {DEFAULT_LISTEN}`; add --public to listen beyond this machine"
    ))
}

fn options(args: &[&str]) -> krabb_core::Result<Options> {
    let ["serve", rest @ ..] = args else {
        return Err(usage());
    };

    let mut options = Options { listen: DEFAULT_LISTEN.into(), public: false };
    let mut rest = rest.iter();

    while let Some(argument) = rest.next() {
        match *argument {
            "--listen" => options.listen = (*rest.next().ok_or_else(usage)?).to_owned(),
            "--public" => options.public = true,
            _ => return Err(usage()),
        }
    }

    Ok(options)
}

/// The address to bind. Anything beyond this machine needs --public, so a typo never exposes
/// Krabb to the network.
fn address(options: &Options) -> krabb_core::Result<SocketAddr> {
    let address: SocketAddr = options.listen.parse().map_err(|_| {
        denied(format!(
            "`{}` is not an address.\nUse an IP address and port, such as {DEFAULT_LISTEN}",
            options.listen
        ))
    })?;

    if !address.ip().is_loopback() && !options.public {
        return Err(denied(format!(
            "{address} is reachable from other machines.\nAdd --public to serve there, ideally \
             behind a TLS reverse proxy"
        )));
    }

    Ok(address)
}

fn setting(declared: (&str, u64, u64)) -> krabb_core::Result<u64> {
    parse(declared, std::env::var(declared.0).ok().as_deref())
}

/// A setting's VALUE as a whole number within its limit, or its default when unset.
fn parse((name, default, limit): (&str, u64, u64), value: Option<&str>) -> krabb_core::Result<u64> {
    let Some(value) = value else {
        return Ok(default);
    };

    value
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|value| (1..=limit).contains(value))
        .ok_or_else(|| denied(format!("{name} must be a whole number from 1 to {limit}")))
}

async fn listen(listener: TcpListener, context: Arc<Context>) {
    let capacity = Arc::new(Semaphore::new(CONNECTIONS));

    loop {
        let (mut stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,

            Err(error) => {
                tracing::warn!(%error, "API accept failed");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
        };

        let Ok(permit) = Arc::clone(&capacity).try_acquire_owned() else {
            let busy = Fault::new(503, "Krabb's API is busy. Try again shortly.");

            let _ = http::refuse(&mut stream, &busy).await;
            continue;
        };

        let context = Arc::clone(&context);

        tokio::spawn(async move {
            let _permit = permit;

            // A client that stops reading must not hold its connection past the longest answer.
            let limit = context.wait + REQUEST_TIMEOUT + MARGIN;

            match tokio::time::timeout(limit, connection(stream, peer.ip(), &context)).await {
                Ok(Err(error)) => tracing::debug!(%error, "API request failed"),
                Err(_) => tracing::debug!("API request ran past its time"),

                Ok(Ok(())) => {}
            }
        });
    }
}

async fn connection(mut stream: TcpStream, peer: IpAddr, context: &Context) -> std::io::Result<()> {
    if !context.limiter.allow(peer, std::time::Instant::now()) {
        let fault = Fault::new(429, "Too many requests from this address. Wait a minute.");

        return http::fault(&mut stream, &fault).await;
    }

    let request = match tokio::time::timeout(REQUEST_TIMEOUT, http::read(&mut stream)).await {
        Ok(Ok(request)) => request,
        Ok(Err(fault)) => return http::fault(&mut stream, &fault).await,

        Err(_) => {
            return http::fault(&mut stream, &Fault::new(408, "The request timed out.")).await;
        }
    };

    // A page on another site must not reach Krabb through the browser of someone using it.
    if request.origin.as_deref().is_some_and(|origin| !loopback(origin)) {
        let fault = Fault::new(403, "Browsers on other sites may not call this API.");

        return http::fault(&mut stream, &fault).await;
    }

    let Some(token) = request.token.clone() else {
        let fault = Fault::new(401, "Send the client's key as `Authorization: Bearer <key>`.");

        return http::fault(&mut stream, &fault).await;
    };

    if let Err(fault) = host::authenticate(&context.emitter, &token).await {
        return http::fault(&mut stream, &fault).await;
    }

    route(&mut stream, context, &request, &token).await
}

fn loopback(origin: &str) -> bool {
    let host = origin.split("://").nth(1).unwrap_or(origin);
    let host = host.split('/').next().unwrap_or_default();

    let name = match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };

    name == "localhost" || name.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

async fn route(
    stream: &mut TcpStream,
    context: &Context,
    request: &Incoming,
    token: &str,
) -> std::io::Result<()> {
    let segments = request.segments();

    match (request.method.as_str(), segments.as_slice()) {
        ("GET", ["v1", "models"]) => openai::models(stream, context, token).await,

        ("POST", ["v1", "chat", "completions"]) => {
            openai::complete(stream, context, request, token).await
        }

        ("GET", ["v1", "agents"]) => {
            native::pass(stream, context, token, "agents_list", json!({})).await
        }

        ("POST", ["v1", "messages"]) => native::message(stream, context, request, token).await,

        ("GET", ["v1", "tasks", task]) => {
            native::pass(stream, context, token, "task_read", json!({"task": task})).await
        }

        ("DELETE", ["v1", "tasks", task]) => {
            native::pass(stream, context, token, "task_cancel", json!({"task": task})).await
        }

        ("POST", ["v1", "tasks", task, "approve"]) => {
            native::decide(stream, context, request, token, task, true).await
        }

        ("POST", ["v1", "tasks", task, "deny"]) => {
            native::decide(stream, context, request, token, task, false).await
        }

        ("POST", ["v1", "tasks", task, "pause"]) => {
            native::pass(stream, context, token, "task_pause", json!({"task": task})).await
        }

        ("POST", ["v1", "tasks", task, "resume"]) => {
            native::pass(stream, context, token, "task_resume", json!({"task": task})).await
        }

        ("POST", ["v1", "tasks", task, "steer"]) => {
            native::steer(stream, context, request, token, task).await
        }

        ("POST", ["v1", "commands"]) => native::command(stream, context, request, token).await,

        ("GET", ["v1", "approvals"]) => {
            native::pass(stream, context, token, "approvals_list", json!({})).await
        }

        ("GET", ["v1", "conversations"]) => {
            native::pass(stream, context, token, "conversations_list", json!({})).await
        }

        ("GET", ["v1", "conversations", conversation]) => {
            let arguments = json!({"conversation": conversation});

            native::pass(stream, context, token, "conversation_read", arguments).await
        }

        (_, path) if known(path) => {
            http::fault(stream, &Fault::new(405, "This route does not take that method.")).await
        }

        _ => http::fault(stream, &Fault::new(404, "There is no such route.")).await,
    }
}

/// Whether PATH is a route under some other method, so a wrong method reads as 405.
fn known(path: &[&str]) -> bool {
    matches!(
        path,
        ["v1", "models" | "agents" | "messages" | "commands" | "approvals" | "conversations"]
            | ["v1", "chat", "completions"]
            | ["v1", "tasks" | "conversations", _]
            | ["v1", "tasks", _, "approve" | "deny" | "pause" | "resume" | "steer"]
    )
}

#[cfg(test)]
mod tests;
