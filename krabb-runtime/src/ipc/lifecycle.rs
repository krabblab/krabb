//! Plugin setup, update, load, unload, and uninstall, plus backups and status reports.

use super::*;

pub(super) async fn setup(request: &IpcRequest, state: &State) -> IpcResponse {
    let (Some(id), Some(path)) =
        (request.params["id"].as_str(), request.params["credentials"].as_str())
    else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "Plugin ID and credential path are required.",
        );
    };

    if let Err(error) = crate::setup::activation(&state.home, id, std::path::Path::new(path)) {
        return IpcResponse::fail(request.id, -32000, error.to_string());
    }

    load(request, state).await
}

pub(super) async fn update(request: &IpcRequest, state: &State) -> IpcResponse {
    let (Some(id), Some(snapshot), Some(hash)) = (
        request.params["id"].as_str(),
        request.params["snapshot"].as_str(),
        request.params["hash"].as_str(),
    ) else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "Plugin update requires ID, snapshot and hash.",
        );
    };

    match crate::updates::replace(&state.home, &state.plugins, id, snapshot, hash).await {
        Ok(value) => IpcResponse::ok(request.id, value),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

pub(super) async fn load(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "plugin.load.id is required.");
    };

    let capability = if id == state.channel {
        if !crate::ready_at(
            id,
            Some(&crate::setup::path(&state.home)),
            &crate::credentials::key_path(&state.home),
        ) {
            return IpcResponse::fail(request.id, -32000, "Channel credentials are not ready.");
        }

        Some(Capability::Channel)
    } else if id == state.model {
        Some(Capability::Model)
    } else {
        None
    };

    match crate::load_plugin(&state.home, id, capability, false, &state.config, &state.plugins)
        .await
    {
        Ok(hello) => IpcResponse::ok(
            request.id,
            json!({"id": hello.id, "version": hello.version, "loaded": true}),
        ),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

pub(super) async fn attach(request: &IpcRequest, state: &State) -> IpcResponse {
    if let Some(id) = request.params["id"].as_str()
        && state.plugins.get(id).await.is_some()
    {
        state.plugins.detached.write().await.remove(id);
        return IpcResponse::ok(request.id, json!({"id": id, "loaded": true}));
    }

    load(request, state).await
}

pub(super) async fn drop_deliveries(request: &IpcRequest, state: &State) -> IpcResponse {
    let Ok(_lifecycle) = timeout(CANCEL_WAIT, state.plugins.lifecycle.write()).await else {
        return IpcResponse::fail(
            request.id,
            -32000,
            "Active work did not settle for delivery drop.",
        );
    };

    dispatch(request, state)
        .unwrap_or_else(|error| IpcResponse::fail(request.id, -32000, error.to_string()))
}

pub(super) async fn unload(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str().filter(|id| crate::valid(id)) else {
        return IpcResponse::fail(request.id, -32602, "plugin.unload.id is required.");
    };

    let Ok(_lifecycle) = timeout(CANCEL_WAIT, state.plugins.lifecycle.write()).await else {
        return IpcResponse::fail(
            request.id,
            -32000,
            "Active work did not settle for plugin detach.",
        );
    };

    if request.method == "plugin.detach" {
        state.plugins.detached.write().await.insert(id.into());
    }

    match crate::unload_plugin(id, &state.plugins).await {
        Ok(unloaded) => IpcResponse::ok(request.id, json!({"id": id, "unloaded": unloaded})),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

pub(super) async fn uninstall(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str().filter(|id| crate::valid(id)) else {
        return IpcResponse::fail(request.id, -32602, "plugin.uninstall.id is invalid.");
    };

    let Ok(_lifecycle) = timeout(CANCEL_WAIT, state.plugins.lifecycle.write()).await else {
        return IpcResponse::fail(request.id, -32000, "Active work did not settle for uninstall.");
    };

    let result = async {
        let lock = crate::load_lock_at(&state.home)?;
        let version = lock.plugins.get(id).map(|entry| entry.version.clone());
        let (sessions, deliveries) = crate::last_plugin_state(&lock, id, &state.home);
        let purged = if request.params["force"] == true && (sessions || deliveries) {
            let response = dispatch(
                &IpcRequest::call(
                    request.id,
                    "",
                    "state.purge",
                    json!({
                        "yes": true, "sessions": sessions, "deliveries": deliveries,
                    }),
                ),
                state,
            )?;
            Some(response.result.ok_or("State purge failed.")?)
        } else {
            None
        };

        let guard = dispatch(&IpcRequest::call(request.id, "", "plugin.guard", json!({})), state)?
            .result
            .ok_or("State guard failed.")?;
        crate::check_plugin_state(&lock, id, &state.home, &guard)?;
        let unloaded = crate::unload_plugin(id, &state.plugins).await?;
        let removal = crate::remove_guarded(
            crate::PluginRemove { id: id.into(), yes: true },
            &state.home,
            |lock| crate::check_plugin_state(lock, id, &state.home, &guard),
        );

        let revoked = match removal {
            Ok(revoked) => revoked,

            Err(error) => {
                if unloaded {
                    crate::load_plugin(&state.home, id, None, false, &state.config, &state.plugins)
                        .await?;
                }

                return Err(error);
            }
        };

        // An uninstalled scheduler leaves runs no one will accept, so they end now rather than
        // at the next start.
        let ended = match state.sessions.lock() {
            Ok(mut store) => crate::schedules::finish::end_orphaned(&state.home, &mut store),

            // The plugin is already removed; its runs end at the next start instead.
            Err(_) => {
                tracing::warn!(plugin = %id, "{}", crate::state::POISONED);
                Vec::new()
            }
        };

        for task in ended {
            state.plugins.tasks.cancel(&task);
        }

        Ok::<_, crate::PluginError>(json!({
            "id": id, "version": version, "status": "uninstalled",
            "unloaded": unloaded, "purged": purged, "revoked": revoked,
        }))
    }
    .await;

    match result {
        Ok(value) => IpcResponse::ok(request.id, value),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

/// What this daemon observes about its plugins, with programs checked on its own PATH.
pub(super) async fn runtime(state: &State) -> crate::plugins::Runtime {
    let active = state.plugins.all().await.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    let failures = state.plugins.failures.read().await.clone();
    let home = state.home.clone();
    let policies = state.config.channels.clone();

    // Reading every manifest is file work, so it stays off the IPC thread.
    let (missing, channels) = tokio::task::spawn_blocking(move || {
        let lock = crate::load_lock_at(&home).ok()?;

        // From the configuration this daemon started with, which is what it goes by.
        let started = crate::Config { channels: policies, ..crate::Config::default() };

        let channels =
            (crate::admission::closed(&started, &lock), crate::admission::grouped(&started, &lock));

        Some((crate::requirement::missing(&home, &lock), channels))
    })
    .await
    .ok()
    .flatten()
    .unzip();

    let missing = missing.unwrap_or_default();

    let loaded =
        |ids: Vec<String>| ids.into_iter().filter(|id| active.contains(id)).collect::<Vec<_>>();

    let (closed, grouped) =
        channels.map(|(closed, grouped)| (loaded(closed), loaded(grouped))).unzip();

    let build = Some(crate::version_label().to_owned());

    crate::plugins::Runtime { active, failures, missing, build, closed, grouped }
}

/// The installed plugins with their manifests and runtime states, as `krabb plugin list` shows.
///
/// `{"states": false}` skips the states, whose credential checks may decrypt the store or
/// probe a sign-in, for a client that only needs the inventory.
pub(super) async fn plugin_list(request: &IpcRequest, state: &State) -> IpcResponse {
    let wanted = request.params["states"] != false;
    let runtime = if wanted { Some(runtime(state).await) } else { None };

    let home = state.home.clone();

    let items = tokio::task::spawn_blocking(move || {
        let states = runtime
            .and_then(|runtime| {
                let lock = crate::load_lock_at(&home).ok()?;

                Some(crate::status::plugin_states(&home, &lock, Some(runtime)))
            })
            .unwrap_or_default();

        plugin_items(&home, true, &states)
    })
    .await;

    match items {
        Ok(items) => IpcResponse::ok(request.id, json!({"items": items})),
        Err(_) => IpcResponse::fail(request.id, -32000, "The plugin list stopped unexpectedly."),
    }
}

pub(super) async fn active(request: &IpcRequest, state: &State) -> IpcResponse {
    let detached = state.plugins.detached.read().await.iter().cloned().collect::<Vec<_>>();
    let runtime = runtime(state).await;

    IpcResponse::ok(
        request.id,
        json!({"items": runtime.active, "detached": detached, "failures": runtime.failures,
            "missing": runtime.missing, "build": runtime.build, "closed": runtime.closed,
            "groups_only": runtime.grouped}),
    )
}

/// How long a plugin gets to pause its writes for a backup before it is copied while it runs.
const QUIESCE_WAIT: Duration = Duration::from_secs(5);

/// Backs up the home while the daemon runs. Plugins that pause for it stay paused for the copy,
/// and the session store stays locked while its own files are copied, so a turn's save waits
/// instead of tearing the copy.
pub(super) async fn backup(request: &IpcRequest, state: &State) -> IpcResponse {
    let args: crate::backup::CreateArgs = match serde_json::from_value(request.params.clone()) {
        Ok(args) => args,
        Err(error) => return IpcResponse::fail(request.id, -32602, error.to_string()),
    };

    let Some(destination) = args.to.clone() else {
        return IpcResponse::fail(request.id, -32602, "backup.create.to is required.");
    };

    // Only plugins that declare saved state have anything to pause.
    let stateful = crate::load_lock_at(&state.home)
        .map(|lock| {
            lock.plugins
                .into_iter()
                .filter(|(_, entry)| entry.state.is_some())
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let home = state.home.clone();
    let sessions = Arc::clone(&state.sessions);

    let created =
        paused(&state.plugins, stateful, request.id, QUIESCE_WAIT, move |live, copied| {
            let layout = krabb_file::Layout::of(&home);

            let running = crate::backup::Running { store: &sessions, live, copied };

            crate::backup::create(&layout, &destination, &args, Some(running))
        })
        .await;

    match created {
        Ok(Ok(manifest)) => IpcResponse::ok(request.id, json!({"manifest": manifest})),
        Ok(Err(error)) => IpcResponse::fail(request.id, -32000, error.to_string()),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

/// Asks the plugins IDS name to pause their writes, runs COPY with those that did not, and
/// resumes the paused ones once COPY calls back that their state is copied, or ends. A paused
/// plugin's slot stays held from its pause to its resume, so calls to it wait in the host: none
/// writes while its state is copied and none is dropped. Each plugin gets WAIT for its slot
/// and for each answer.
pub(super) async fn paused<T: Send + 'static>(
    plugins: &crate::Plugins,
    ids: Vec<String>,
    request: u64,
    wait: Duration,
    copy: impl FnOnce(Vec<String>, Box<dyn FnOnce() + Send>) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let mut held = Vec::new();
    let mut live = Vec::new();

    for id in ids {
        let Some(plugin) = plugins.get(&id).await else { continue };

        // A plugin busy with a long call is copied while it runs rather than stalling the
        // backup, and with it every plugin already paused.
        let Ok(mut slot) =
            tokio::time::timeout(wait, Arc::clone(&plugin.process).lock_owned()).await
        else {
            live.push(id);
            continue;
        };

        let pause = Request::call(request, "quiesce", json!({}));

        if answered(&plugin, &mut slot, pause, wait).await {
            held.push((plugin, slot));
        } else {
            live.push(id);
        }
    }

    let (done, state) = tokio::sync::oneshot::channel::<()>();

    let signal: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = done.send(());
    });

    let mut copy = tokio::task::spawn_blocking(move || copy(live, signal));

    // A copy that fails before the state is done drops its signal, which resumes them too.
    let ended = tokio::select! {
        _ = state => None,
        result = &mut copy => Some(result),
    };

    for (plugin, mut slot) in held {
        let resume = Request::call(request, "resume", json!({}));

        answered(&plugin, &mut slot, resume, wait).await;
    }

    match ended {
        Some(result) => result,
        None => copy.await,
    }
}

/// Sends REQUEST through the held SLOT and whether it succeeded within WAIT. A plugin that
/// runs out restarts, so its late answer is never read as the reply to a later call.
pub(super) async fn answered(
    plugin: &crate::Live,
    slot: &mut tokio::sync::OwnedMutexGuard<Option<crate::Process>>,
    request: Request,
    wait: Duration,
) -> bool {
    let Some(process) = slot.as_mut() else {
        return false;
    };

    let request = crate::messaging::prepare(request, &process.hello.formats);

    match tokio::time::timeout(wait, process.call(request)).await {
        Ok(Ok(response)) => response.error.is_none(),
        Ok(Err(_)) => false,

        Err(_) => {
            if process.restart().await.is_ok() {
                plugin.restarted();
            }

            false
        }
    }
}

/// The status screen `krabb status` prints, for clients that cannot read the host's state.
pub(super) async fn status_report(request: &IpcRequest, state: &State) -> IpcResponse {
    let runtime = runtime(state).await;
    let home = state.home.clone();

    // Credential checks for plugins that did not load may decrypt the store or probe a sign-in.
    let report =
        tokio::task::spawn_blocking(move || crate::status::status_with(&home, Some(runtime))).await;

    match report {
        Ok(Ok(value)) => {
            let installed = value["plugins"].as_u64().unwrap_or(0) as usize;

            let text = crate::status::status_text(&value, installed);

            IpcResponse::ok(request.id, json!({"text": text}))
        }

        Ok(Err(error)) => IpcResponse::fail(request.id, -32000, error.to_string()),
        Err(_) => IpcResponse::fail(request.id, -32000, "The status check stopped unexpectedly."),
    }
}
