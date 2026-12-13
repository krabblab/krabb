use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    future::Future,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex as SyncMutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

#[cfg(unix)]
use rustix::process::{Pid, Signal, getpgid, getpgrp, getsid, kill_process, kill_process_group};
use serde_json::{Value, json};

use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, BufReader},
    process::{Child, Command},
    sync::{mpsc, oneshot},
    time::{Duration, timeout},
};

use crate::{
    Error, Result, jsonl,
    types::{Hello, Protocol, Request, Response},
};

mod diagnostic;
mod emitter;
mod line;
mod process;
mod server;

pub use diagnostic::{diagnostic, named_call};
pub use line::{Line, Tag, Tagger};

pub use server::{
    serve, serve_events, serve_events_concurrent, serve_events_parallel, serve_io, serve_io_events,
    serve_io_events_concurrent, serve_with,
};

#[cfg(all(test, unix))]
use process::*;
use server::*;

const FRAME: usize = jsonl::MAX;
/// Launch retries while a just-written plugin binary is still open for writing elsewhere,
/// such as in a process forked during the write.
const BUSY_RETRIES: u32 = 100;
const BUSY_DELAY: Duration = Duration::from_millis(20);
const NOTES: usize = 256;
const OUTPUT: usize = 32;
const EVENTS: usize = 256;
const CONCURRENT_HANDLERS: usize = 4;

pub fn binary_name(id: &str) -> String {
    format!("krabb-plugin-{id}{}", std::env::consts::EXE_SUFFIX)
}

#[derive(Clone)]
pub struct Emitter {
    output: mpsc::Sender<Value>,
    events: Arc<AtomicUsize>,
    calls: Arc<AtomicU64>,
    replies: Arc<SyncMutex<BTreeMap<u64, oneshot::Sender<crate::types::Response>>>>,
    streams: Arc<SyncMutex<BTreeMap<u64, mpsc::UnboundedSender<Value>>>>,
    /// Set once the host's input ends, so a handler that serves until stopped can stop too.
    closed: Arc<tokio::sync::watch::Sender<bool>>,
    /// The host call this emitter serves, named in its events and requests once the host has
    /// asked for parallel calls, so the host can tell concurrent calls apart.
    origin: Option<u64>,
}

/// How long a plugin waits for the host to answer one call. A tool call can wait for a person
/// to approve it, and the host keeps an approval open for five minutes.
pub const HOST_CALL_LIMIT: Duration = Duration::from_secs(330);

/// How long one agent turn may run, which also bounds a host request made while listening.
pub const TURN_LIMIT: Duration = Duration::from_secs(300);

pub struct Process {
    pub hello: Hello,
    tree: Tree,
    /// The pipes every call shares; `halt` closes its input, `restart` opens a new one.
    line: line::Line,
    /// How many calls the plugin accepts at once; 1 for a plugin that does not say.
    pub parallel: usize,
    stderr: Option<mpsc::Receiver<Vec<u8>>>,
    path: PathBuf,
    args: Vec<OsString>,
    env: Option<Vec<(OsString, OsString)>>,
    /// Whether the plugin's processes can never gain privileges, kept across restarts.
    confined: bool,
}

struct Tree {
    child: Child,
    group: Option<u32>,

    // Windows ends what a plugin started, orphans included, only through a job it began in.
    #[cfg(windows)]
    job: Option<krabb_process::TerminalJob>,
}

#[cfg(test)]
mod tests;
