use std::{
    ffi::OsStr,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    process::Stdio,
};

use krabb_core::{Result, plugin::Process as CoreProcess};

use tokio::{
    process::Command,
    sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore},
    time::{Duration, timeout},
};

#[derive(Clone, Debug, Default)]
pub(crate) struct Cleanup {
    tasks: std::sync::Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<Result<()>>>>>,
}

struct Call {
    process: Option<OwnedMutexGuard<Option<Process>>>,
    cleanup: Cleanup,
    armed: bool,
}

pub(crate) struct Admission {
    process: OwnedMutexGuard<Option<Process>>,
    /// The process slot, relocked after a parallel call to save what the call taught it.
    slot: std::sync::Arc<Mutex<Option<Process>>>,
    /// Held by a call that runs beside others instead of holding the process.
    permit: Option<OwnedSemaphorePermit>,
    pub profile: krabb_core::context::Profile,
    pub cold: bool,
}

fn busy() -> krabb_core::Error {
    krabb_core::failure::Failure::new(krabb_core::failure::Kind::Throttled)
        .error("The provider stayed busy past the request's queue allowance.")
}

/// Waits for the provider within the request's queue allowance. A busy provider is a passing
/// condition, so an expired wait is throttled and retried rather than reported as a limit.
async fn acquire(
    process: std::sync::Arc<Mutex<Option<Process>>>,
    turns: &crate::turns::Turns,
    class: crate::turns::Class,
    deadline: tokio::time::Instant,
) -> Result<OwnedMutexGuard<Option<Process>>> {
    let guard = tokio::time::timeout_at(deadline, turns.acquire(class, process))
        .await
        .map_err(|_| busy())?;

    if tokio::time::Instant::now() >= deadline {
        return Err(busy());
    }

    Ok(guard)
}

/// A refusal the plugin answered deliberately; the process stays healthy and is not restarted.
fn answered(error: &krabb_core::Error) -> bool {
    matches!(
        error,
        krabb_core::Error::Limit(_)
            | krabb_core::Error::Denied(_)
            | krabb_core::Error::Failed { .. }
    )
}

impl Cleanup {
    #[allow(clippy::too_many_arguments)]
    pub async fn admit(
        &self,
        process: std::sync::Arc<Mutex<Option<Process>>>,
        turns: &crate::turns::Turns,
        class: crate::turns::Class,
        model: &str,
        id: u64,
        queued: tokio::time::Instant,
        deadline: tokio::time::Instant,
        calls: usize,
    ) -> Result<Admission> {
        let slot = std::sync::Arc::clone(&process);
        let mut permit = None;

        // A call waits for a free parallel slot without holding the process, so calls already
        // running can finish and save their results.
        let guard = loop {
            let mut guard = acquire(std::sync::Arc::clone(&process), turns, class, queued).await?;

            let Some(semaphore) = guard.as_mut().and_then(|process| process.semaphore(calls))
            else {
                break guard;
            };

            if permit.is_some() {
                break guard;
            }

            if let Ok(taken) = std::sync::Arc::clone(&semaphore).try_acquire_owned() {
                permit = Some(taken);
                break guard;
            }

            drop(guard);

            let waited = tokio::time::timeout_at(queued, semaphore.acquire_owned()).await;

            permit = Some(waited.map_err(|_| busy())?.map_err(|_| busy())?);
        };

        // A call that runs beside others never restarts their process unless its output ended.
        let shared = permit.is_some();
        let mut call = Call { process: Some(guard), cleanup: self.clone(), armed: !shared };

        let process = call
            .process
            .as_mut()
            .unwrap()
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?;

        let cold = process.context.cached(model).is_none();

        let result = if process.hello.capabilities.contains(&krabb_core::types::Capability::Context)
        {
            process.context.profile(&mut process.inner, model, id, deadline).await
        } else {
            Ok(krabb_core::context::Profile::default())
        };

        call.armed = result.as_ref().is_err_and(|error| !answered(error))
            && (!shared || process.inner.line().ended());

        let profile = result?;

        Ok(Admission { process: call.process.take().unwrap(), slot, permit, profile, cold })
    }

    pub async fn call_admitted<F, Fut, C, Cfut>(
        &self,
        admission: Admission,
        request: krabb_core::types::Request,
        deadline: tokio::time::Instant,
        note: F,
        handler: C,
        inbound: Option<tokio::sync::mpsc::UnboundedReceiver<krabb_core::types::Request>>,
    ) -> Result<krabb_core::types::Response>
    where
        F: FnMut(krabb_core::types::Request) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
        C: FnMut(krabb_core::types::Request) -> Cfut,
        Cfut: std::future::Future<Output = Result<krabb_core::types::Response>>,
    {
        let Admission { process, slot, permit, .. } = admission;
        let mut call =
            Call { process: Some(process), cleanup: self.clone(), armed: permit.is_none() };

        let process = call
            .process
            .as_mut()
            .unwrap()
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?;

        let Some(permit) = permit else {
            let limit = deadline.saturating_duration_since(tokio::time::Instant::now());
            // Boxed, as is the parallel call below, so each turn's future stays small.
            let result =
                Box::pin(process.call_prepared(request, limit, note, handler, inbound)).await;

            call.armed = result.is_err() && process.restartable();

            return result;
        };

        let mut request = request;

        // Other calls share this process, so only a plugin whose output ended is restarted.
        let prepared = process.prepare(&mut request, deadline).await;

        call.armed = prepared.is_err() && process.inner.line().ended();

        if let Some(answer) = prepared? {
            return Ok(answer);
        }

        let key = super::compaction::Key::from_request(&request);
        let line = process.inner.line();

        drop(call);

        let limit = deadline.saturating_duration_since(tokio::time::Instant::now());
        let result = Box::pin(line.call(request, limit, note, handler, inbound)).await;

        drop(permit);

        let mut slot = slot.lock().await;

        if let Some(process) = slot.as_mut() {
            match &result {
                Ok(response) => process.context.capture(key, response),

                Err(_) if process.inner.line().ended() => {
                    process.context.invalidate();
                    process.inner.restart().await?;
                    process.recapture();
                }

                Err(_) => {}
            }
        }

        result
    }

    pub async fn compact(
        &self,
        process: std::sync::Arc<Mutex<Option<Process>>>,
        turns: &crate::turns::Turns,
        input: &krabb_core::types::ModelRequest,
        id: u64,
        deadline: tokio::time::Instant,
    ) -> Result<String> {
        let process = acquire(process, turns, crate::turns::Class::Interactive, deadline).await?;
        let mut call = Call { process: Some(process), cleanup: self.clone(), armed: true };

        let process = call
            .process
            .as_mut()
            .unwrap()
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?;

        let result = process.context.summarize(&mut process.inner, input, id, deadline).await;

        call.armed = result.as_ref().is_err_and(|error| !answered(error)) && process.restartable();

        result
    }

    #[cfg(all(test, unix))]
    pub async fn call_full_timeout_async<F, Fut, C, Cfut>(
        &self,
        process: std::sync::Arc<Mutex<Option<Process>>>,
        request: krabb_core::types::Request,
        limit: Duration,
        note: F,
        handler: C,
    ) -> Result<krabb_core::types::Response>
    where
        F: FnMut(krabb_core::types::Request) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
        C: FnMut(krabb_core::types::Request) -> Cfut,
        Cfut: std::future::Future<Output = Result<krabb_core::types::Response>>,
    {
        let deadline = tokio::time::Instant::now() + limit;
        let turns = crate::turns::Turns::default();
        let process = acquire(process, &turns, crate::turns::Class::Interactive, deadline).await?;
        let mut call = Call { process: Some(process), cleanup: self.clone(), armed: true };
        let result = call
            .process
            .as_mut()
            .unwrap()
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?
            .call_full_timeout_async(
                request,
                deadline.saturating_duration_since(tokio::time::Instant::now()),
                note,
                handler,
            )
            .await;
        call.armed = result.is_err();
        result
    }

    pub async fn call(
        &self,
        process: std::sync::Arc<Mutex<Option<Process>>>,
        request: krabb_core::types::Request,
    ) -> Result<krabb_core::types::Response> {
        let process = process.lock_owned().await;
        self.call_locked(process, request).await
    }

    pub async fn call_locked(
        &self,
        process: OwnedMutexGuard<Option<Process>>,
        request: krabb_core::types::Request,
    ) -> Result<krabb_core::types::Response> {
        let mut call = Call { process: Some(process), cleanup: self.clone(), armed: true };
        let result = call
            .process
            .as_mut()
            .unwrap()
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?
            .call(request)
            .await;
        call.armed = result.is_err();
        result
    }

    pub async fn finish(&self) -> Result<()> {
        let tasks = std::mem::take(&mut *self.tasks.lock().expect("Cleanup lock is poisoned."));
        let mut result = Ok(());

        for task in tasks {
            let cleanup = task
                .await
                .map_err(|error| {
                    krabb_core::Error::Protocol(format!("Request cleanup failed: {error}"))
                })
                .and_then(|result| result);

            if result.is_ok() {
                result = cleanup;
            }
        }

        result
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }

        let mut process = self.process.take().unwrap();
        let task = tokio::spawn(async move {
            if let Some(process) = process.as_mut() {
                process.context.invalidate();
                let result = process.inner.restart().await;
                process.recapture();

                if let Some(containers) = &process.containers {
                    // Retain the request lock and turn until detached commands are gone.
                    while let Err(error) = containers.clear().await {
                        tracing::warn!(error = %super::diagnostic(error.to_string()),
                            "Cancelled tool container cleanup failed, retrying.");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }

                result?;
            }

            Ok(())
        });

        self.cleanup.tasks.lock().expect("Cleanup lock is poisoned.").push(task);
    }
}

pub(crate) struct Process {
    inner: CoreProcess,
    containers: Option<Containers>,
    pub context: super::compaction::Context,
    pub image: Option<super::updates::Image>,
    /// Whether the manifest declares that this channel shows approval prompts.
    pub approvals: bool,
    /// How long the channel's typing indicator lasts, when its manifest declares it.
    pub typing: Option<super::typing::Indicator>,
    /// The plugin whose stderr is logged, again after every restart.
    pub diagnostics: Option<String>,
    /// Calls that may run at once, set at the first call the plugin can run in parallel.
    calls: Option<std::sync::Arc<Semaphore>>,
}

struct Containers {
    runtime: String,
    directory: PathBuf,
}

impl From<CoreProcess> for Process {
    fn from(inner: CoreProcess) -> Self {
        Self {
            inner,
            containers: None,
            context: super::compaction::Context::default(),
            image: None,
            approvals: false,
            typing: None,
            diagnostics: None,
            calls: None,
        }
    }
}

impl Deref for Process {
    type Target = CoreProcess;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Process {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Process {
    pub async fn call(
        &mut self,
        request: krabb_core::types::Request,
    ) -> Result<krabb_core::types::Response> {
        let limit = request_limit(&request);

        self.call_stream_timeout_async(request, limit, |_| async { Ok(()) }).await
    }

    pub async fn call_stream_timeout_async<F, Fut>(
        &mut self,
        request: krabb_core::types::Request,
        limit: Duration,
        note: F,
    ) -> Result<krabb_core::types::Response>
    where
        F: FnMut(krabb_core::types::Request) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.call_full_timeout_async(request, limit, note, |_| async {
            Err(krabb_core::Error::Protocol("Plugin requested an unsupported host method.".into()))
        })
        .await
    }

    pub async fn call_full_async<F, Fut, C, Cfut>(
        &mut self,
        request: krabb_core::types::Request,
        note: F,
        handler: C,
    ) -> Result<krabb_core::types::Response>
    where
        F: FnMut(krabb_core::types::Request) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
        C: FnMut(krabb_core::types::Request) -> Cfut,
        Cfut: std::future::Future<Output = Result<krabb_core::types::Response>>,
    {
        let limit = request_limit(&request);

        self.call_full_timeout_async(request, limit, note, handler).await
    }

    pub async fn call_full_timeout_async<F, Fut, C, Cfut>(
        &mut self,
        request: krabb_core::types::Request,
        limit: Duration,
        note: F,
        handler: C,
    ) -> Result<krabb_core::types::Response>
    where
        F: FnMut(krabb_core::types::Request) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
        C: FnMut(krabb_core::types::Request) -> Cfut,
        Cfut: std::future::Future<Output = Result<krabb_core::types::Response>>,
    {
        self.call_prepared(request, limit, note, handler, None).await
    }

    /// Prepares context, forwards optional host notes during the call, and captures the reply.
    pub async fn call_prepared<F, Fut, C, Cfut>(
        &mut self,
        mut request: krabb_core::types::Request,
        limit: Duration,
        note: F,
        handler: C,
        inbound: Option<tokio::sync::mpsc::UnboundedReceiver<krabb_core::types::Request>>,
    ) -> Result<krabb_core::types::Response>
    where
        F: FnMut(krabb_core::types::Request) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
        C: FnMut(krabb_core::types::Request) -> Cfut,
        Cfut: std::future::Future<Output = Result<krabb_core::types::Response>>,
    {
        let deadline = tokio::time::Instant::now() + limit;

        if let Some(answer) = self.prepare(&mut request, deadline).await? {
            return Ok(answer);
        }

        let key = super::compaction::Key::from_request(&request);
        let limit = deadline.saturating_duration_since(tokio::time::Instant::now());

        let response = match inbound {
            Some(inbound) => {
                self.inner
                    .call_full_timeout_inbound_async(request, limit, note, handler, inbound)
                    .await?
            }

            None => self.inner.call_full_timeout_async(request, limit, note, handler).await?,
        };

        self.context.capture(key, &response);
        Ok(response)
    }

    /// Whether a failed call may restart this plugin: it runs one call at a time, or its output
    /// already ended, so no other call is cut off.
    fn restartable(&self) -> bool {
        self.inner.parallel <= 1 || self.inner.line().ended()
    }

    /// The slots for calls that run at once, when both the plugin and CALLS allow more than
    /// one.
    fn semaphore(&mut self, calls: usize) -> Option<std::sync::Arc<Semaphore>> {
        let limit = calls.min(self.inner.parallel);

        if limit <= 1 {
            return None;
        }

        // One slot stays free for the call that holds the process instead of a permit.
        Some(std::sync::Arc::clone(
            self.calls.get_or_insert_with(|| std::sync::Arc::new(Semaphore::new(limit - 1))),
        ))
    }

    /// Fits REQUEST to the model's context, or answers it with the refusal a person should
    /// see when it cannot fit.
    async fn prepare(
        &mut self,
        request: &mut krabb_core::types::Request,
        deadline: tokio::time::Instant,
    ) -> Result<Option<krabb_core::types::Response>> {
        let id = request.id();

        match self.context.prepare(&mut self.inner, request, deadline).await {
            Ok(()) => Ok(None),

            Err(error) => match id {
                Some(id) if answered(&error) => Ok(Some(krabb_core::failure::response(id, error))),
                _ => Err(error),
            },
        }
    }

    #[cfg(all(test, unix))]
    pub async fn start_with<I, S>(path: impl AsRef<Path>, args: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Ok(CoreProcess::start_with(path, args).await?.into())
    }

    pub async fn start_with_env<I, S, E, K, V>(
        path: impl AsRef<Path>,
        args: I,
        env: E,
    ) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let args = args.into_iter().map(|arg| arg.as_ref().to_os_string()).collect();

        let env = env
            .into_iter()
            .map(|(key, value)| (key.as_ref().to_os_string(), value.as_ref().to_os_string()))
            .collect();

        Self::launch(path.as_ref(), args, env, false).await
    }

    /// Starts a plugin whose processes can never gain privileges, as every plugin but the
    /// tools plugin runs, so the sudo rule for approved admin commands serves no other plugin.
    pub async fn start_confined_with_env(
        path: &Path,
        env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    ) -> Result<Self> {
        Self::launch(path, Vec::new(), env, true).await
    }

    async fn launch(
        path: &Path,
        args: Vec<std::ffi::OsString>,
        mut env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
        confined: bool,
    ) -> Result<Self> {
        let runtime = env
            .iter()
            .find(|(key, _)| key == "KRABB_SANDBOX_RUNTIME")
            .and_then(|(_, value)| value.to_str())
            .filter(|value| matches!(*value, "docker" | "podman"));
        let containers = if let Some(runtime) = runtime {
            let parent = env
                .iter()
                .find(|(key, _)| key == "KRABB_HOME")
                .map(|(_, value)| PathBuf::from(value))
                .unwrap_or_else(std::env::temp_dir);
            let directory = parent.join(format!("krabb-containers-{}", super::ipc::token()?));
            let builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };

            builder.create(&directory)?;
            #[cfg(windows)]
            krabb_file::service(&directory)?;
            Some(Containers { runtime: runtime.into(), directory })
        } else {
            None
        };

        env.retain(|(key, _)| key != "KRABB_SANDBOX_TRACKING");

        if let Some(containers) = &containers {
            env.push((
                "KRABB_SANDBOX_TRACKING".into(),
                containers.directory.as_os_str().to_owned(),
            ));
        }

        let started = match confined {
            true => CoreProcess::start_confined_with_env(path.to_path_buf(), args, env).await,
            false => CoreProcess::start_with_env(path, args, env).await,
        };

        let inner = match started {
            Ok(inner) => inner,

            Err(error) => {
                if let Some(containers) = &containers {
                    let _ = std::fs::remove_dir(&containers.directory);
                }

                return Err(error);
            }
        };

        Ok(Self {
            inner,
            containers,
            context: super::compaction::Context::default(),
            image: None,
            approvals: false,
            typing: None,
            diagnostics: None,
            calls: None,
        })
    }

    pub async fn restart(&mut self) -> Result<()> {
        self.context.invalidate();

        // The new process states its own call limit.
        self.calls = None;
        let result = self.inner.restart().await;

        self.recapture();

        if let Some(containers) = &self.containers {
            containers.clear().await?;
        }

        result
    }

    /// Logs a restarted plugin's stderr again, through its new line, on every restart path.
    fn recapture(&mut self) {
        if let Some(plugin) = &self.diagnostics
            && let Some(stderr) = self.inner.take_stderr()
        {
            super::launch::capture_plugin_stderr(plugin.clone(), stderr, self.inner.line());
        }
    }

    /// Stops the process but keeps its image, so a failed replacement can restart it.
    pub async fn halt(&mut self) -> Result<()> {
        self.context.invalidate();
        self.inner.halt().await;

        if let Some(containers) = &self.containers {
            containers.clear().await?;
        }

        Ok(())
    }

    pub async fn stop(mut self) -> Result<()> {
        self.halt().await?;

        if let Some(containers) = self.containers {
            std::fs::remove_dir(containers.directory)?;
        }

        Ok(())
    }
}

fn request_limit(request: &krabb_core::types::Request) -> Duration {
    const USUAL: Duration = Duration::from_secs(120);

    let krabb_core::types::Request::Call { method, params, .. } = request else {
        return USUAL;
    };

    // A call bounded to the files that a conversation may see carries the tool's own inside.
    let (method, params) = match method.as_str() {
        "visible" => (params["method"].as_str().unwrap_or_default(), &params["params"]),
        method => (method, params),
    };

    match method {
        "generate" => crate::TURN_LIMIT,

        "shell_run" => {
            let command = params[krabb_core::limits::SHELL_SECONDS].as_u64().unwrap_or(0);

            USUAL.max(Duration::from_secs(command) + crate::limits::SHELL_GRACE)
        }

        _ => USUAL,
    }
}

impl Containers {
    async fn clear(&self) -> Result<()> {
        for entry in std::fs::read_dir(&self.directory)? {
            let path = entry?.path();
            let id = match std::fs::read_to_string(path.join("id")) {
                Ok(id) => id.trim().to_owned(),

                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::remove_dir_all(path)?;
                    continue;
                }

                Err(error) => return Err(error.into()),
            };

            if !(12..=128).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(krabb_core::Error::Protocol("Invalid tracked container ID.".into()));
            }

            let status = timeout(
                Duration::from_secs(10),
                Command::new(&self.runtime)
                    .args(["rm", "--force", &id])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .status(),
            )
            .await
            .map_err(|_| krabb_core::Error::Protocol("Container cleanup timed out.".into()))??;

            if !status.success() {
                // The plugin may have removed the container just before it was killed.
                let listed = timeout(
                    Duration::from_secs(10),
                    Command::new(&self.runtime)
                        .args(["ps", "--all", "--quiet", "--filter", &format!("id={id}")])
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .kill_on_drop(true)
                        .output(),
                )
                .await
                .map_err(|_| {
                    krabb_core::Error::Protocol("Container cleanup timed out.".into())
                })??;

                if !listed.status.success() || !listed.stdout.is_empty() {
                    return Err(krabb_core::Error::Protocol("Container cleanup failed.".into()));
                }
            }

            std::fs::remove_dir_all(path)?;
        }

        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use krabb_core::types::Request;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn the_host_outwaits_the_command_it_asked_for() {
        let limit = |method: &str, params| request_limit(&Request::call(1, method, params));
        let long = serde_json::json!({"seconds": 540});

        let visible = serde_json::json!({"method": "shell_run", "params": long});

        assert_eq!(limit("shell_run", long.clone()), Duration::from_secs(550));
        assert_eq!(limit("visible", visible), Duration::from_secs(550));
        assert_eq!(limit("shell_run", serde_json::json!({"seconds": 5})), Duration::from_secs(120));
        assert_eq!(limit("git_run", long), Duration::from_secs(120));
    }

    const EXECUTION: &str = r#"
import json, sys
calls = []
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    calls.append(request)
    if method == 'hello':
        result = {'id':'fixture','version':'0.1.0','protocol':{'major':0,'minor':1},
                  'capabilities':['model','context']}
    elif method == 'model.info':
        result = {'window':{'tokens':4096,'output':512},'execution':{
            'deployment':'unknown','identity':'fixture-v1','streaming':True,
            'cancellation':False,'usage':False,'recoverable':False,'deadlines':True}}
    elif method == 'generate':
        if request['params']['model'] == 'noted':
            print(json.dumps({'jsonrpc':'2.0','method':'chunk','params':{'text':'started'}}),flush=True)
        result = {'text':'finished','stop':'stop'}
    elif method == 'calls': result = calls
    elif method == 'shutdown': break
    else: result = {}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#;

    /// A plugin that writes a diagnostic to stderr while it serves `generate`.
    const NOISY: &str = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {'id':'fixture','version':'0.1.0','protocol':{'major':0,'minor':1},
                  'capabilities':[]}
    elif request['method'] == 'generate':
        print('still thinking', file=sys.stderr, flush=True)
        result = {}
    else: break
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"#;

    /// Records the spans each plugin diagnostic was logged in, innermost last.
    #[derive(Clone, Default)]
    struct Diagnostics(std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>);

    impl<S> tracing_subscriber::Layer<S> for Diagnostics
    where
        S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if !event.metadata().fields().iter().any(|field| field.name() == "diagnostic") {
                return;
            }

            let spans = context
                .event_scope(event)
                .into_iter()
                .flat_map(|scope| scope.from_root())
                .map(|span| span.name().to_owned())
                .collect();

            self.0.lock().unwrap().push(spans);
        }
    }

    #[tokio::test]
    async fn plugin_diagnostics_are_logged_under_the_task_that_made_the_call() {
        use tracing_subscriber::layer::SubscriberExt;

        let diagnostics = Diagnostics::default();
        let subscriber = tracing_subscriber::registry().with(diagnostics.clone());
        let _default = tracing::subscriber::set_default(subscriber);

        let mut process = Process::start_with("python3", ["-u", "-c", NOISY]).await.unwrap();
        let stderr = process.take_stderr().unwrap();

        super::super::launch::capture_plugin_stderr("fixture".into(), stderr, process.line());

        let call = process.call(Request::call(2, "generate", serde_json::json!({})));
        let span = tracing::error_span!("task", task = "task-9");

        tracing::Instrument::instrument(call, span).await.unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        while diagnostics.0.lock().unwrap().is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(*diagnostics.0.lock().unwrap(), [vec!["task".to_owned()]]);

        process.stop().await.unwrap();
    }

    #[tokio::test]
    async fn restarted_plugins_keep_their_stderr_captured() {
        let mut process = Process::start_with("python3", ["-u", "-c", EXECUTION]).await.unwrap();

        process.restart().await.unwrap();

        assert!(process.take_stderr().is_some());

        process.diagnostics = Some("fixture".into());
        process.restart().await.unwrap();

        assert!(process.take_stderr().is_none());

        process.stop().await.unwrap();
    }

    #[tokio::test]
    async fn renewable_calls_receive_the_same_context_preparation_as_plain_calls() {
        let mut process = Process::start_with("python3", ["-u", "-c", EXECUTION]).await.unwrap();
        let (_renewals, inbound) = tokio::sync::mpsc::unbounded_channel();

        let response = process
            .call_prepared(
                Request::call(
                    2,
                    "generate",
                    serde_json::json!({"model":"fixture", "messages":[], "stream":false}),
                ),
                Duration::from_secs(5),
                |_| async { Ok(()) },
                |_| async { unreachable!() },
                Some(inbound),
            )
            .await
            .unwrap();

        assert!(response.error.is_none());

        let calls = process
            .call(Request::call(3, "calls", serde_json::json!({})))
            .await
            .unwrap()
            .result
            .unwrap();

        let generated =
            calls.as_array().unwrap().iter().find(|call| call["method"] == "generate").unwrap();

        assert!(generated["params"]["generation"]["limits"]["total_millis"].as_u64().unwrap() > 0);

        process.stop().await.unwrap();
    }

    #[tokio::test]
    async fn provider_queue_wait_neither_renews_deadlines_nor_dispatches_expired_requests() {
        for expired in [false, true] {
            let process = Process::start_with("python3", ["-u", "-c", EXECUTION]).await.unwrap();
            let process = std::sync::Arc::new(Mutex::new(Some(process)));
            let guard = process.lock().await;
            let cleanup = Cleanup::default();

            tokio::time::pause();

            let request = cleanup.call_full_timeout_async(
                std::sync::Arc::clone(&process),
                Request::call(
                    2,
                    "generate",
                    serde_json::json!({
                        "model":"fixture", "messages":[], "stream":false,
                    }),
                ),
                Duration::from_millis(1_000),
                |_| async { Ok(()) },
                |_| async { unreachable!() },
            );

            tokio::pin!(request);

            tokio::select! {
                biased;
                result = &mut request => panic!("Queued request completed early: {result:?}"),

                _ = std::future::ready(()) => {}
            }

            let elapsed = if expired { 1_001 } else { 200 };

            tokio::time::advance(Duration::from_millis(elapsed)).await;

            if expired {
                let result =
                    tokio::time::timeout(Duration::from_secs(2), &mut request).await.unwrap();

                assert!(matches!(result, Err(krabb_core::Error::Failed { failure, .. })
                    if failure.kind == krabb_core::failure::Kind::Throttled));

                tokio::time::resume();
                drop(guard);
            } else {
                drop(guard);
                tokio::time::resume();

                assert!(request.await.unwrap().error.is_none());
            }

            assert!(cleanup.tasks.lock().unwrap().is_empty());

            let mut locked = process.lock().await;

            let response = locked
                .as_mut()
                .unwrap()
                .call(Request::call(3, "calls", serde_json::json!({})))
                .await
                .unwrap();

            let calls = response.result.unwrap();

            let generated =
                calls.as_array().unwrap().iter().find(|call| call["method"] == "generate");

            if expired {
                assert!(generated.is_none());
            } else {
                let total = generated.unwrap()["params"]["generation"]["limits"]["total_millis"]
                    .as_u64()
                    .unwrap();

                assert!(total > 0 && total <= 800);
            }

            assert_eq!(
                calls.as_array().unwrap().iter().filter(|call| call["method"] == "hello").count(),
                1
            );

            locked.take().unwrap().stop().await.unwrap();
        }
    }

    #[tokio::test]
    async fn interrupted_call_cleanup_refreshes_execution_metadata_before_reusing_the_provider() {
        let process = Process::start_with("python3", ["-u", "-c", EXECUTION]).await.unwrap();
        let process = std::sync::Arc::new(Mutex::new(Some(process)));
        let cleanup = Cleanup::default();
        let noted = std::sync::Arc::new(tokio::sync::Notify::new());
        let input = serde_json::json!({"model":"noted","messages":[],"stream":true});

        {
            let signal = std::sync::Arc::clone(&noted);
            let request = cleanup.call_full_timeout_async(
                std::sync::Arc::clone(&process),
                Request::call(2, "generate", input.clone()),
                Duration::from_secs(5),
                move |_| {
                    let signal = std::sync::Arc::clone(&signal);
                    async move {
                        signal.notify_one();
                        std::future::pending::<Result<()>>().await
                    }
                },
                |_| async { unreachable!() },
            );
            tokio::pin!(request);
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::select! {
                    biased;
                    result = &mut request => panic!("Request did not wait for interruption: \
                        {result:?}"),

                    _ = noted.notified() => {}
                }
            })
            .await
            .unwrap();
        }

        cleanup.finish().await.unwrap();

        let mut locked = process.lock().await;
        let live = locked.as_mut().unwrap();
        let response = live.call(Request::call(3, "generate", input)).await.unwrap();

        assert!(response.error.is_none());

        let calls = live
            .call(Request::call(4, "calls", serde_json::json!({})))
            .await
            .unwrap()
            .result
            .unwrap();

        assert_eq!(
            calls
                .as_array()
                .unwrap()
                .iter()
                .filter(|request| request["method"] == "model.info")
                .count(),
            1
        );

        locked.take().unwrap().stop().await.unwrap();
    }

    #[tokio::test]
    async fn model_calls_can_use_more_than_two_minutes() {
        let root = crate::tests::test_root("model-deadline");

        fs::create_dir_all(&root).unwrap();

        let script = r#"
import json, pathlib, sys, time
root = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {'id':'fixture', 'version':'0.1.0', 'protocol':{'major':0,'minor':1},
                  'capabilities':['model']}
    elif request['method'] == 'generate':
        (root / 'ready').touch()
        while not (root / 'finish').exists():
            time.sleep(0.01)
        result = {'text':'finished', 'stop':'stop'}
    elif request['method'] == 'shutdown':
        break
    else:
        result = {}
    print(json.dumps({'jsonrpc':'2.0', 'id':request['id'], 'result':result}), flush=True)
"#;

        let process = Process::start_with("python3", ["-u", "-c", script, root.to_str().unwrap()])
            .await
            .unwrap();

        let process = std::sync::Arc::new(Mutex::new(Some(process)));
        let cleanup = Cleanup::default();

        let request = cleanup.call_full_timeout_async(
            std::sync::Arc::clone(&process),
            Request::call(2, "generate", serde_json::json!({})),
            crate::TURN_LIMIT,
            |_| async { Ok(()) },
            |_| async { unreachable!() },
        );

        tokio::pin!(request);

        timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    result = &mut request => panic!("model completed early: {result:?}"),

                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        if root.join("ready").exists() { break; }
                    }
                }
            }
        })
        .await
        .unwrap();

        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(121)).await;

        tokio::select! {
            biased;
            result = &mut request => panic!("model timed out before the turn deadline: {result:?}"),

            _ = std::future::ready(()) => {}
        }

        tokio::time::resume();

        fs::write(root.join("finish"), "").unwrap();

        let response = timeout(Duration::from_secs(5), &mut request).await.unwrap().unwrap();

        assert_eq!(response.result.unwrap()["text"], "finished");

        cleanup.finish().await.unwrap();
        process.lock().await.take().unwrap().stop().await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn cancelled_calls_and_stop_remove_detached_containers() {
        let root = std::env::temp_dir()
            .join(format!("krabb-container-test-{}", crate::ipc::token().unwrap()));

        fs::create_dir(&root).unwrap();

        let plugin = root.join("plugin");
        let runtime = root.join("docker");

        fs::write(&plugin, r#"#!/bin/sh
set -eu
while IFS= read -r request; do
    case "$request" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"id":"tools","version":"0.1.0","protocol":{"major":0,"minor":1},"capabilities":["tool"]}}'
            ;;
        *'"method":"shell"'*)
            mkdir "$KRABB_SANDBOX_TRACKING/active"
            IFS= read -r pid < "$KRABB_ROOT/child"
            printf '%s\n' "$pid" > "$KRABB_SANDBOX_TRACKING/active/id"
            : > "$KRABB_ROOT/ready"
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
        *) exit 2 ;;
    esac
done
"#).unwrap();

        fs::write(
            &runtime,
            r#"#!/bin/sh
set -eu
PATH=/usr/bin:/bin
export PATH
root=${0%/*}
if [ "$1" = ps ]; then
    pid=${5#id=}
    if kill -0 "$pid" 2>/dev/null; then printf '%s\n' "$pid"; fi
    exit 0
fi
if [ ! -f "$root/allow-removal" ]; then
    : > "$root/removal-rejected"
    while [ ! -f "$root/allow-removal" ]; do sleep 0.01; done
    exit 1
fi
if [ "$1" = rm ]; then
    kill -9 "$3" 2>/dev/null || true
    : > "$root/stopped"
fi
"#,
        )
        .unwrap();

        for path in [&plugin, &runtime] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }

        let mut child = container(&root);

        let mut process = Process::start_with_env(
            &plugin,
            std::iter::empty::<&str>(),
            [
                ("KRABB_ROOT", root.as_os_str()),
                ("PATH", OsStr::new("/usr/bin:/bin")),
                ("KRABB_SANDBOX_RUNTIME", OsStr::new("docker")),
            ],
        )
        .await
        .unwrap();

        let containers = process.containers.as_mut().unwrap();

        containers.runtime = runtime.display().to_string();

        let directory = containers.directory.clone();

        let process = std::sync::Arc::new(Mutex::new(Some(process)));
        let cleanup = Cleanup::default();

        {
            let response = cleanup.call(
                std::sync::Arc::clone(&process),
                Request::call(2, "shell", serde_json::json!({})),
            );
            tokio::pin!(response);
            timeout(Duration::from_secs(5), async {
                loop {
                    tokio::select! {
                        result = &mut response => panic!("shell finished early: {result:?}"),

                        _ = tokio::time::sleep(Duration::from_millis(10)) => {
                            if root.join("ready").exists() { break; }
                        }
                    }
                }
            })
            .await
            .unwrap();

            let queued = Cleanup::default();

            assert!(
                timeout(
                    Duration::from_millis(20),
                    queued.call(
                        std::sync::Arc::clone(&process),
                        Request::call(3, "ping", serde_json::json!({})),
                    )
                )
                .await
                .is_err()
            );

            assert!(queued.tasks.lock().unwrap().is_empty());
        }

        let finished = cleanup.finish();

        tokio::pin!(finished);

        timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    result = &mut finished => panic!("cleanup finished early: {result:?}"),

                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        if root.join("removal-rejected").exists() { break; }
                    }
                }
            }
        })
        .await
        .unwrap();

        assert!(timeout(Duration::from_millis(250), &mut finished).await.is_err());
        assert!(process.try_lock().is_err());
        assert!(directory.join("active/id").exists());
        assert!(child.try_wait().unwrap().is_none());

        fs::write(root.join("allow-removal"), "").unwrap();
        timeout(Duration::from_secs(5), finished).await.unwrap().unwrap();

        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        assert!(root.join("stopped").exists());
        assert!(!timeout(Duration::from_secs(5), child.wait()).await.unwrap().unwrap().success());

        fs::remove_file(root.join("ready")).unwrap();
        fs::remove_file(root.join("stopped")).unwrap();

        let mut process = process.lock().await.take().unwrap();
        let mut child = container(&root);

        start_shell(&mut process, &root).await;
        process.stop().await.unwrap();

        assert!(root.join("stopped").exists());
        assert!(!directory.exists());
        assert!(!timeout(Duration::from_secs(5), child.wait()).await.unwrap().unwrap().success());

        fs::remove_dir_all(root).unwrap();
    }

    fn container(root: &Path) -> tokio::process::Child {
        // The runtime owns a process outside the plugin's session, like a container daemon.
        let mut command = std::process::Command::new("/bin/sleep");

        command.arg("60").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        krabb_process::isolate_session(&mut command);

        let child = Command::from(command).kill_on_drop(true).spawn().unwrap();

        fs::write(root.join("child"), format!("{:012}\n", child.id().unwrap())).unwrap();
        child
    }

    async fn start_shell(process: &mut Process, root: &Path) {
        let response = process.call(Request::call(2, "shell", serde_json::json!({})));

        tokio::pin!(response);

        timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    result = &mut response => panic!("shell finished early: {result:?}"),

                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        if root.join("ready").exists() { break; }
                    }
                }
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn cleanup_retains_failed_and_invalid_records_for_retry() {
        let directory = std::env::temp_dir()
            .join(format!("krabb-container-cleanup-{}", crate::ipc::token().unwrap()));

        fs::create_dir_all(directory.join("active")).unwrap();
        fs::write(directory.join("active/id"), "bad id").unwrap();

        let containers = Containers { runtime: "krabb-missing-runtime".into(), directory };

        assert!(containers.clear().await.is_err());

        fs::write(containers.directory.join("active/id"), "0123456789abcdef").unwrap();

        assert!(containers.clear().await.is_err());
        assert!(containers.directory.join("active/id").exists());

        fs::remove_dir_all(containers.directory.join("active")).unwrap();
        fs::create_dir(containers.directory.join("creating")).unwrap();
        containers.clear().await.unwrap();
        fs::remove_dir(containers.directory).unwrap();
    }
}
