//! Serves the daemon: plugins, IPC, channels, and the scheduler.

use crate::*;

pub async fn serve() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let stop = Arc::new(Stop::new());

    backstop(Arc::clone(&stop), || {});
    stop_on_terminate(Arc::clone(&stop))?;
    serve_controlled(&home(), stop, || Ok(())).await
}

/// Signals STOP when the process receives SIGTERM. Service managers and container runtimes
/// stop the daemon with SIGTERM, which would otherwise end it at once, mid-turn and with its
/// plugins still running.
#[cfg(unix)]
fn stop_on_terminate(stop: Arc<Stop>) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;

    tokio::spawn(async move {
        if terminate.recv().await.is_some() {
            info!("Stopping the daemon, as asked.");
            stop.signal();
        }
    });

    Ok(())
}

#[cfg(not(unix))]
fn stop_on_terminate(_stop: Arc<Stop>) -> std::io::Result<()> {
    Ok(())
}

/// Ends this process once STOP has been signalled for `SHUTDOWN_BACKSTOP`, after BEFORE.
/// Aborting a task cannot end blocking work, and the runtime waits for it on exit, so only
/// ending the process guarantees that a stop releases the binaries an uninstall or update
/// replaces. Tests never arm it, since it would end the test binary.
pub(crate) fn backstop(stop: Arc<Stop>, before: impl FnOnce() + Send + 'static) {
    tokio::spawn(async move {
        stop.notified().await;

        std::thread::spawn(|| {
            std::thread::sleep(SHUTDOWN_BACKSTOP);
            error!("The daemon did not stop in time, so it ended itself.");

            before();
            std::process::exit(1);
        });
    });
}

pub(crate) async fn serve_controlled(
    root: &Path,
    stop: Arc<Stop>,
    on_ready: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Settled before anything is read, because restoring replaces the configuration too.
    if upgrade::settles_updates() && upgrade::state(root).is_dir() {
        match upgrade::recover(root, &home_service(root), upgrade::Caller::Daemon).await {
            Ok(Some(outcome)) => {
                info!(kept = %outcome.kept, to = %outcome.to, "Recovered an interrupted update.");

                // The service manager starts the restored daemon after this one exits.
                if outcome.kept != VERSION {
                    return Err(format!(
                        "Krabb {} was restored after an interrupted update, so the service \
                         restarts with it.",
                        outcome.kept
                    )
                    .into());
                }
            }

            Ok(None) => {}

            // Refusing to start would only restart the daemon forever, so it serves and status
            // keeps offering the rollback.
            Err(error) => {
                error!(error = %diagnostic(sentence(error.to_string())), "Update recovery failed.");
            }
        }
    }

    // Before the configuration is read, so what the note asks for is what happens now. Not beside
    // another daemon, which still goes by what it read, while this one ends at its lock.
    if !locks::daemon_runs(root)
        && let Err(error) = krabbfile::restarted(root)
    {
        error!(error = %diagnostic(sentence(error.to_string())), "An import's note stays.");
    }

    // Serving is better than not, and the settings an import wrote are the ones somebody chose.
    if krabbfile::pending(root).is_some() {
        warn!("An import was cut off, so settings and plugins may not fit together.");
    }

    let channel_id = std::env::var("KRABB_CHANNEL").unwrap_or_else(|_| "telegram".into());

    let config = load_config_at(root)?;
    config.validate()?;
    let (model_id, model) = selection::current(&config, (None, None), (None, None));

    serve_inner(root, &channel_id, &model_id, &model, false, stop, on_ready).await
}

pub(crate) async fn serve_inner(
    root: &Path,
    channel_id: &str,
    model_id: &str,
    model: &str,
    force: bool,
    stop: Arc<Stop>,
    on_ready: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    init_at(root)?;
    let _daemon_lock = daemon_lock(root).map_err(phase("Opening the state"))?;
    recover_plugins(root).map_err(phase("Recovering plugins"))?;

    for name in ["run/ipc.token", "run/ipc.port", "ipc.token", "ipc.port"] {
        remove_stale(&crate::home::at(root, name)).await?;
    }

    let config: Config = load_config_at(root)?;
    config
        .validate()
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;

    storage::retain(root, &config.limits).map_err(phase("Checking storage"))?;
    updates(root, &config.updates.plugins)?;

    let mut loaded = sessions_at(root)?;

    loaded.limits = config.limits.clone();

    // A scheduler uninstalled while the daemon was stopped leaves runs no one will accept; they
    // end here, before the worker could resume them.
    schedules::finish::end_orphaned(root, &mut loaded);

    let workspace = workspace_root_at(root);
    reclaim_worktrees(root, &loaded);
    storage::prune(root);
    let sessions = Arc::new(Mutex::new(loaded));
    let mut gate = approval::Gate::with_rules(config.rules.clone())?;

    gate.life = config.limits.approval();

    let pending = Arc::new(AsyncMutex::new(gate));
    let token = ipc::token()?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let cancels = Arc::new(Mutex::new(BTreeMap::new()));
    let plugins = Plugins {
        config: Arc::new(config.clone()),
        inference: inference::History::open(root),
        tasks: Arc::new(tasks::Signals {
            ceiling: Some(config.inference.task_ceiling_millis()),
            ..tasks::Signals::default()
        }),
        ..Plugins::default()
    };

    let ipc_state = Arc::new(ipc::State {
        token: token.clone(),
        sessions: Arc::clone(&sessions),
        stop: Arc::clone(&stop),
        slots: Arc::new(tokio::sync::Semaphore::new(ipc::CLIENTS)),
        cancels: Arc::clone(&cancels),
        root: workspace,
        home: root.to_owned(),
        approval_mode: config.approval.clone(),
        pending: Arc::clone(&pending),
        plugins: plugins.clone(),
        config: config.clone(),
        channel: channel_id.to_owned(),
        model: model_id.to_owned(),
    });

    let detached = upgrade::carried(root);

    for id in &detached {
        info!(plugin = %id, "Plugin detached before the update stays detached.");
    }

    plugins.detached.write().await.extend(detached.iter().cloned());

    if channel_id == model_id {
        if !detached.contains(channel_id)
            && let Err(error) = load_plugin(root, channel_id, None, force, &config, &plugins).await
        {
            warn!(plugin = channel_id, error = %diagnostic(sentence(error.to_string())), "Plugin failed to start.");
        }
    } else {
        if (force || ready(channel_id))
            && !detached.contains(channel_id)
            && let Err(error) =
                load_plugin(root, channel_id, Some(Capability::Channel), force, &config, &plugins)
                    .await
        {
            warn!(plugin = channel_id, error = %diagnostic(sentence(error.to_string())), "Plugin failed to start.");
        }

        if binary_at(model_id, root).is_some()
            && !detached.contains(model_id)
            && let Err(error) =
                load_plugin(root, model_id, Some(Capability::Model), force, &config, &plugins).await
        {
            warn!(plugin = model_id, error = %diagnostic(sentence(error.to_string())), "Plugin failed to start.");
        }
    }

    for id in installed_at(root) {
        if id != channel_id
            && id != model_id
            && !detached.contains(&id)
            && let Err(error) = load_plugin(root, &id, None, force, &config, &plugins).await
        {
            warn!(plugin = %id, error = %diagnostic(sentence(error.to_string())), "Plugin failed to start.");
        }
    }

    secure(crate::home::at(root, "run/ipc.token"), token.as_bytes())?;
    secure(crate::home::at(root, "run/ipc.port"), port.to_string().as_bytes())?;
    let ipc_task = tokio::spawn(ipc::serve(listener, ipc_state));

    info!(channel = channel_id, model = model_id, "Daemon is running on local IPC.");

    let scheduler_task = tokio::spawn(schedules::execution::supervise(
        plugins.clone(),
        Arc::clone(&sessions),
        Arc::clone(&stop),
        root.to_owned(),
        config.clone(),
        workspace_root_at(root),
        model_id.to_owned(),
        model.to_owned(),
    ));

    let storage_task =
        tokio::spawn(storage::maintain(root.to_owned(), config.limits.clone(), Arc::clone(&stop)));

    let update_task = tokio::spawn(crate::autoupdate::run_loop(
        root.to_owned(),
        Arc::clone(&sessions),
        Arc::clone(&stop),
    ));

    let worker = tokio::spawn(tasks::run(tasks::Context {
        plugins: plugins.clone(),
        sessions: Arc::clone(&sessions),
        stop: Arc::clone(&stop),
        home: root.to_owned(),
        config: config.clone(),
        approvals: Arc::clone(&pending),
    }));

    let approval_mode = config.approval_mode();
    let outcome = match on_ready() {
        Ok(()) => {
            channels::run(channels::Context {
                plugins: plugins.clone(),
                sessions: Arc::clone(&sessions),
                stop: Arc::clone(&stop),
                cancels: Arc::clone(&cancels),
                policies: selection::channels(&config),
                provider: model_id.to_owned(),
                model: model.to_owned(),
                approval_mode,
                home: root.to_owned(),
                media: media_root_at(root),
                approvals: pending,
            })
            .await
        }

        Err(error) => Err(error.into()),
    };

    stop.signal();

    let deadline = tokio::time::Instant::now() + SHUTDOWN_LIMIT;

    finish("storage maintenance", storage_task, deadline).await;
    finish("scheduled updates", update_task, deadline).await;
    finish("the scheduler", scheduler_task, deadline).await;
    finish("background tasks", worker, deadline).await;
    finish("local IPC", ipc_task, deadline).await;

    debug!("Stopping plugins.");
    let _ = std::fs::remove_file(crate::home::at(root, "run/ipc.token"));
    let _ = std::fs::remove_file(crate::home::at(root, "run/ipc.port"));
    let mut cleanup = None;
    let deadline = tokio::time::Instant::now() + SHUTDOWN_LIMIT;

    // Each stop can wait seconds for a graceful exit, so plugins stop together. A stop also
    // waits for the plugin's lock, which a detached IPC client may hold for a whole turn.
    let mut stops: tokio::task::JoinSet<_> = plugins
        .all()
        .await
        .into_iter()
        .map(|(id, process)| async move {
            debug!(plugin = %id, "Stopping plugin.");

            let Ok(stopped) = tokio::time::timeout_at(deadline, process.stop()).await else {
                warn!(plugin = %id, "A plugin did not stop in time, so it was ended.");
                return Ok(());
            };

            debug!(plugin = %id, "Plugin stopped.");
            stopped
        })
        .collect();

    // A panicking stop must not abort the others halfway, so it is raised once all finish.
    let mut panic = None;

    while let Some(stopped) = stops.join_next().await {
        match stopped {
            Ok(Ok(())) => {}

            Ok(Err(error)) => {
                cleanup.get_or_insert(error);
            }

            Err(error) if error.is_panic() => {
                panic.get_or_insert(error.into_panic());
            }

            Err(_) => {}
        }
    }

    debug!("Plugins stopped.");

    if let Some(panic) = panic {
        std::panic::resume_unwind(panic);
    }

    outcome?;

    if let Some(error) = cleanup {
        return Err(error.into());
    }

    info!("Daemon stopped.");
    Ok(())
}

/// Waits for the host task NAME until DEADLINE, then ends it. Ending one is like a crash, which
/// recovery already handles, and a daemon that never ends keeps its binaries locked.
async fn finish<T>(
    name: &str,
    mut task: tokio::task::JoinHandle<T>,
    deadline: tokio::time::Instant,
) {
    debug!(task = name, "Stopping a host task.");

    if tokio::time::timeout_at(deadline, &mut task).await.is_ok() {
        return;
    }

    warn!(task = name, "A host task did not stop in time, so it was ended.");
    task.abort();

    // An aborted task ends at its next await; one stuck in blocking code is left to the backstop.
    let _ = tokio::time::timeout(ABORT_WAIT, task).await;
}

/// Names the startup phase in an error and keeps its kind for callers that match on it.
fn phase(name: &'static str) -> impl FnOnce(std::io::Error) -> std::io::Error {
    move |error| std::io::Error::new(error.kind(), format!("{name} failed: {error}"))
}

/// Removes a file left by an earlier daemon. Windows can deny access for a moment after the
/// process that held it exits, so a denial is retried briefly before it is reported.
async fn remove_stale(path: &Path) -> std::io::Result<()> {
    let mut attempts = 0;

    loop {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),

            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),

            Err(error)
                if cfg!(windows)
                    && error.kind() == std::io::ErrorKind::PermissionDenied
                    && !path.is_dir()
                    && attempts < 40 =>
            {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            Err(error) => {
                return Err(std::io::Error::new(
                    error.kind(),
                    format!("Removing {} failed: {error}", path.display()),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn terminate_stops_the_daemon_gracefully() {
        let stop = Arc::new(Stop::new());

        stop_on_terminate(Arc::clone(&stop)).unwrap();

        let sent = std::process::Command::new("kill")
            .args(["-TERM", &std::process::id().to_string()])
            .status()
            .unwrap();

        assert!(sent.success());
        tokio::time::timeout(crate::tests::PATIENCE, stop.notified()).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_host_task_that_ignores_the_stop_is_ended_at_the_deadline() {
        let (dropped, observed) = tokio::sync::oneshot::channel::<()>();

        let task = tokio::spawn(async move {
            let _dropped = dropped;
            std::future::pending::<()>().await;
        });

        let started = tokio::time::Instant::now();

        finish("a stuck task", task, started + SHUTDOWN_LIMIT).await;

        assert_eq!(started.elapsed(), SHUTDOWN_LIMIT);
        assert!(observed.await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_host_task_that_stops_is_not_waited_for() {
        let started = tokio::time::Instant::now();

        finish("a quick task", tokio::spawn(async {}), started + SHUTDOWN_LIMIT).await;

        assert!(started.elapsed() < SHUTDOWN_LIMIT);
    }

    #[test]
    fn startup_errors_name_their_phase_and_keep_their_kind() {
        let error = phase("Recovering plugins")(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Access is denied.",
        ));

        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), "Recovering plugins failed: Access is denied.");
    }

    #[tokio::test]
    async fn stale_files_are_removed_and_failures_name_the_file() {
        let root = crate::tests::test_root("stale-files");
        let file = root.join("ipc.token");

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&file, "old").unwrap();

        remove_stale(&file).await.unwrap();
        remove_stale(&file).await.unwrap();

        assert!(!file.exists());

        let error = remove_stale(&root).await.unwrap_err();

        assert!(error.to_string().starts_with(&format!("Removing {} failed:", root.display())));

        std::fs::remove_dir_all(root).unwrap();
    }
}
