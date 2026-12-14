//! Starts, supervises, calls, and stops a plugin process and every process it spawns.

use super::*;

impl Drop for Tree {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.and_then(external_group) {
            let _ = kill_session(group, Signal::KILL);
        }

        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate();
        }

        let _ = self.child.start_kill();
    }
}

impl Process {
    pub async fn start(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Self::start_with(path, std::iter::empty::<&std::ffi::OsStr>()).await
    }

    pub async fn start_with_env<I, S, E, K, V>(
        path: impl AsRef<std::path::Path>,
        args: I,
        env: E,
    ) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<std::ffi::OsStr>,
        V: AsRef<std::ffi::OsStr>,
    {
        let path = path.as_ref().to_path_buf();
        let args = args.into_iter().map(|arg| arg.as_ref().to_os_string()).collect::<Vec<_>>();

        let env = env
            .into_iter()
            .map(|(key, value)| (key.as_ref().to_os_string(), value.as_ref().to_os_string()))
            .collect::<Vec<_>>();

        Self::start_owned(path, args, Some(env), false).await
    }

    /// Starts a plugin like [`Self::start_with_env`] whose processes can never gain privileges,
    /// so an admin rule meant for approved commands cannot serve it.
    pub async fn start_confined_with_env(
        path: PathBuf,
        args: Vec<OsString>,
        env: Vec<(OsString, OsString)>,
    ) -> Result<Self> {
        Self::start_owned(path, args, Some(env), true).await
    }

    pub async fn start_with<I, S>(path: impl AsRef<std::path::Path>, args: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let path = path.as_ref().to_path_buf();
        let args = args.into_iter().map(|arg| arg.as_ref().to_os_string()).collect::<Vec<_>>();
        Self::start_owned(path, args, None, false).await
    }

    async fn start_owned(
        path: PathBuf,
        args: Vec<OsString>,
        env: Option<Vec<(OsString, OsString)>>,
        confined: bool,
    ) -> Result<Self> {
        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new(&path);
            krabb_process::isolate_session(command.as_std_mut());
            command
        };

        #[cfg(target_os = "linux")]
        if confined {
            krabb_process::forbid_privileges(command.as_std_mut());
        }

        #[cfg(not(target_os = "linux"))]
        let _ = confined;

        #[cfg(not(unix))]
        let mut command = Command::new(&path);
        command.args(&args);

        if let Some(ref env) = env {
            command
                .env_clear()
                .envs(env.iter().map(|(key, value)| (key, value)))
                .env("KRABB_PLUGIN_GROUP", "1");
        }

        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        command.creation_flags(krabb_process::CREATE_SUSPENDED);

        let child = spawn(&mut command).await?;

        #[cfg(unix)]
        let group = child.id().and_then(child_group);

        #[cfg(windows)]
        let group = child.id();

        #[cfg(windows)]
        let mut child = child;

        // The plugin starts suspended, so the job holds it before it can start anything else;
        // one that cannot join stays suspended, so it is ended here.
        #[cfg(windows)]
        let job = {
            let joined = krabb_process::TerminalJob::new().and_then(|job| {
                let id =
                    child.id().ok_or_else(|| std::io::Error::other("The plugin has no ID."))?;

                job.assign_and_resume(id).map(|()| job)
            });

            match joined {
                Ok(job) => Some(job),

                Err(error) => {
                    let _ = child.start_kill();

                    return Err(Error::Io(error));
                }
            }
        };

        #[cfg(windows)]
        let mut tree = Tree { child, group, job };

        #[cfg(not(windows))]
        let mut tree = Tree { child, group };

        let stderr = tree.child.stderr.take().map(|mut stream| {
            let (sender, receiver) = mpsc::channel(64);

            tokio::spawn(async move {
                let mut buffer = [0; 1024];

                loop {
                    match tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await {
                        Ok(0) | Err(_) => break,

                        Ok(count) => {
                            let _ = sender.try_send(buffer[..count].to_vec());
                        }
                    }
                }
            });

            receiver
        });

        let result = async {
            let stdout = tree
                .child
                .stdout
                .take()
                .ok_or_else(|| Error::Handshake("missing stdout".into()))?;

            let mut input = BufReader::new(stdout);
            let request =
                Request::call(1, "hello", json!({"protocol": Protocol::CURRENT, "parallel": true}));

            let mut stdin =
                tree.child.stdin.take().ok_or_else(|| Error::Handshake("missing stdin".into()))?;

            // A plugin that quits at once may close its input before the greeting arrives.
            jsonl::write(&mut stdin, &request)
                .await
                .map_err(|_| Error::Handshake("plugin exited before hello".into()))?;

            let response: Response =
                timeout(Duration::from_secs(5), jsonl::read(&mut input, FRAME))
                    .await
                    .map_err(|_| Error::Handshake("timeout".into()))??
                    .ok_or_else(|| Error::Handshake("plugin exited before hello".into()))?;

            if response.id != 1 || !response.valid() {
                return Err(Error::Handshake("invalid hello response".into()));
            }

            let value = response.result.ok_or_else(|| {
                Error::Handshake(
                    response.error.map_or_else(|| "empty response".into(), |e| e.message),
                )
            })?;

            // A plugin that runs calls in parallel says how many; older plugins say nothing.
            let parallel = value
                .get("parallel")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                .unwrap_or(1)
                .max(1);

            let hello: Hello = serde_json::from_value(value)?;

            if hello.id.trim().is_empty() || hello.version.trim().is_empty() {
                return Err(Error::Handshake("invalid hello metadata".into()));
            }

            if !Protocol::CURRENT.compatible(hello.protocol) {
                return Err(Error::Protocol(format!("{} {:?}.", hello.id, hello.protocol)));
            }

            Ok::<_, Error>((hello, parallel, input, stdin))
        }
        .await;

        match result {
            Ok((hello, parallel, input, output)) => Ok(Self {
                hello,
                tree,
                line: line::Line::start(input, output, parallel > 1),
                parallel,
                stderr,
                path,
                args,
                env,
                confined,
            }),

            Err(error) => {
                stop_tree(&mut tree).await;
                Err(error)
            }
        }
    }

    /// A handle for calls that run beside others, when the plugin accepts that.
    pub fn line(&self) -> Line {
        self.line.clone()
    }

    pub fn take_stderr(&mut self) -> Option<mpsc::Receiver<Vec<u8>>> {
        self.stderr.take()
    }

    pub async fn call(&mut self, request: Request) -> Result<Response> {
        self.call_stream(request, |_| {}).await
    }

    pub async fn notify(&mut self, request: Request) -> Result<()> {
        if !request.valid() || request.id().is_some() {
            return Err(Error::Protocol("notifications must be valid JSON-RPC notes".into()));
        }

        self.line.write(&request).await
    }

    pub async fn call_stream<F>(&mut self, request: Request, mut note: F) -> Result<Response>
    where
        F: FnMut(Request),
    {
        self.call_stream_async(request, move |request| {
            note(request);
            std::future::ready(Ok(()))
        })
        .await
    }

    pub async fn call_stream_async<F, Fut>(&mut self, request: Request, note: F) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        self.call_stream_timeout_async(request, Duration::from_secs(120), note).await
    }

    pub async fn call_stream_timeout_async<F, Fut>(
        &mut self,
        request: Request,
        limit: Duration,
        note: F,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        self.call_full_timeout_async(request, limit, note, |request| async move {
            let method = match request {
                Request::Call { method, .. } | Request::Note { method, .. } => method,
            };

            Err(Error::Protocol(format!("plugin sent an unsupported request: {method}")))
        })
        .await
    }

    pub async fn call_full_async<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        note: F,
        call: C,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.call_full_timeout_async(request, Duration::from_secs(120), note, call).await
    }

    pub async fn call_full_timeout_async<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        limit: Duration,
        note: F,
        mut call: C,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.call_stream_with_lifetime(
            request,
            Some(limit),
            note,
            move |request, _| call(request),
            None,
        )
        .await
    }

    /// Like `call_full_timeout_async`, also forwarding host notes to the plugin mid-call.
    pub async fn call_full_timeout_inbound_async<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        limit: Duration,
        note: F,
        mut call: C,
        inbound: mpsc::UnboundedReceiver<Request>,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.call_stream_with_lifetime(
            request,
            Some(limit),
            note,
            move |request, _| call(request),
            Some(inbound),
        )
        .await
    }

    pub async fn call_full_timeout_stream_async<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        limit: Duration,
        note: F,
        call: C,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request, mpsc::UnboundedSender<Request>) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.call_stream_with_lifetime(request, Some(limit), note, call, None).await
    }

    pub async fn listen_stream_async<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        note: F,
        call: C,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request, mpsc::UnboundedSender<Request>) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.call_stream_with_lifetime(request, None, note, call, None).await
    }

    /// Listens like `listen_stream_async`, and also sends the plugin each request INBOUND yields,
    /// such as the lines a CLI relays from its own input.
    pub async fn listen_inbound_async<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        note: F,
        call: C,
        inbound: mpsc::UnboundedReceiver<Request>,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request, mpsc::UnboundedSender<Request>) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.call_stream_with_lifetime(request, None, note, call, Some(inbound)).await
    }

    async fn call_stream_with_lifetime<F, Fut, C, Cfut>(
        &mut self,
        request: Request,
        limit: Option<Duration>,
        note: F,
        call: C,
        inbound: Option<mpsc::UnboundedReceiver<Request>>,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request, mpsc::UnboundedSender<Request>) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.line.exchange(request, limit, note, call, inbound).await
    }

    pub async fn restart(&mut self) -> Result<()> {
        stop_tree(&mut self.tree).await;
        self.tree.group = None;

        let replacement = Self::start_owned(
            self.path.clone(),
            self.args.clone(),
            self.env.clone(),
            self.confined,
        )
        .await?;

        *self = replacement;
        Ok(())
    }

    /// Stops the process gracefully but keeps it restartable from the same executable.
    pub async fn halt(&mut self) {
        let shutdown = self.call(Request::call(9_999, "shutdown", serde_json::json!({})));
        let _ = timeout(Duration::from_secs(2), shutdown).await;

        // Closing stdin lets a plugin blocked on its input reader exit without the grace wait. A
        // plugin that stopped reading can hold a write forever, so stopping never waits on it.
        let _ = timeout(Duration::from_secs(2), self.line.close()).await;

        let _ = timeout(Duration::from_secs(2), self.tree.child.wait()).await;

        stop_tree(&mut self.tree).await;

        // The group is gone and its ID may be reused, so later stops must not signal it.
        self.tree.group = None;
    }

    pub async fn stop(mut self) -> Result<()> {
        self.halt().await;
        Ok(())
    }
}

#[cfg(any(unix, windows))]
fn busy(error: &std::io::Error) -> bool {
    krabb_process::busy(error)
}

#[cfg(not(any(unix, windows)))]
fn busy(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::ExecutableFileBusy
}

async fn spawn(command: &mut Command) -> std::io::Result<Child> {
    let mut attempt = 0;

    loop {
        match command.spawn() {
            Err(error) if busy(&error) && attempt < BUSY_RETRIES => {
                attempt += 1;
                tokio::time::sleep(BUSY_DELAY).await;
            }

            result => return result,
        }
    }
}

/// Ends the plugin and everything it started, after the graceful phase its callers give it.
async fn stop_tree(tree: &mut Tree) {
    #[cfg(unix)]
    // An empty session cannot gain members, so the grace period is only for survivors.
    if let Some(group) = tree.group.and_then(external_group)
        && kill_session(group, Signal::TERM)
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
        kill_session(group, Signal::KILL);
    }

    // A job ends every process in it, descendants whose parent already exited included.
    #[cfg(windows)]
    if let Some(job) = &tree.job {
        job.terminate();
    }

    let _ = tree.child.kill().await;

    let _ = tree.child.wait().await;
}

#[cfg(unix)]
fn child_group(id: u32) -> Option<u32> {
    let child = Pid::from_raw(i32::try_from(id).ok()?)?;

    (getpgid(Some(child)).ok()? == child).then_some(id)
}

#[cfg(unix)]
pub(super) fn external_group(id: u32) -> Option<Pid> {
    let group = Pid::from_raw(i32::try_from(id).ok()?)?;
    (group != getpgrp()).then_some(group)
}

#[cfg(unix)]
/// Signals the plugin's process group and session; returns whether a live member remains.
pub(super) fn kill_session(group: Pid, signal: Signal) -> bool {
    if group == getpgrp() {
        return false;
    }

    let grouped = kill_process_group(group, signal).is_ok();

    // Listing after the group signal reports what outlived it, including members forked before.
    let Ok(output) = std::process::Command::new("ps").args(["-eo", "pid=,pgid=,stat="]).output()
    else {
        return true;
    };

    if !output.status.success() {
        return grouped;
    }

    let current = std::process::id();
    let mut found = false;

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();

        let Some(pid) =
            fields.next().and_then(|value| value.parse::<i32>().ok()).and_then(Pid::from_raw)
        else {
            continue;
        };

        let Some(pgid) =
            fields.next().and_then(|value| value.parse::<i32>().ok()).and_then(Pid::from_raw)
        else {
            continue;
        };

        // Exited processes stay listed and signalable until an unrelated reaper collects them.
        if fields.next().is_none_or(|state| state.starts_with(['Z', 'X'])) {
            continue;
        }

        if pid.as_raw_pid() as u32 != current
            && (pgid == group || getsid(Some(pid)).ok() == Some(group))
        {
            let _ = kill_process_group(pgid, signal);
            let _ = kill_process(pid, signal);
            found = true;
        }
    }

    found
}
