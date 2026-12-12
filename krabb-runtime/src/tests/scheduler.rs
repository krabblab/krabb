use super::*;

#[cfg(unix)]
#[tokio::test]
async fn scheduler_rpc_stops_waiting_when_daemon_shutdown_is_signaled() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = registry([process]).await;
    let (_, scheduler) = plugins.find(Capability::Scheduler).await.unwrap();
    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);

    let notifier = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        signal.signal();
    });

    let result =
        super::super::scheduler_call(&scheduler, 1, "claim", serde_json::json!({}), &stop).await;

    assert!(result.is_none());

    notifier.await.unwrap();
    stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_outcome_waits_for_the_next_sweep_without_rerunning_work() {
    let script = r#"
finished=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"finish"'*)
            if [ "$finished" = 0 ]; then
                finished=1
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32000,"message":"temporary save failure"}}'
            else
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"finished":true,"status":"completed"}}'
            fi ;;
        *'"method":"report"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"reported":true}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let root = test_root("schedule-finish-retry");
    let home = root.join("home");

    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    let process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = registry([process]).await;
    let (id, scheduler) = plugins.find(super::super::Capability::Scheduler).await.unwrap();
    let owner = super::super::schedules::finish::Owner { id: &id, scheduler: &scheduler };

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    let item = serde_json::json!({"id":42, "run_id":7, "name":"backup", "text":"check the backup",
        "context":{"origin":{"channel":"cli", "session":"cli-default"}}});

    let workspace = std::env::temp_dir().canonicalize().unwrap();
    let mut run = crate::tasks::scheduled(&id, item, 9001, workspace, "codex", "test").unwrap();
    let task = run.id.clone();

    run.status = super::super::state::TaskStatus::Completed;
    run.result = Some("Backup verified.".into());
    sessions.lock().unwrap().enqueue_task(run).unwrap();

    let stop = Stop::new();
    let mut call = 10;

    // The first hand-back is refused; the run waits, and nothing runs again.
    super::super::schedules::finish::sweep(&plugins, &sessions, &home, &owner, &stop, &mut call)
        .await;

    assert!(sessions.lock().unwrap().tasks[&task].reporting());

    super::super::schedules::finish::sweep(&plugins, &sessions, &home, &owner, &stop, &mut call)
        .await;

    {
        let store = sessions.lock().unwrap();

        let run = &store.tasks[&task];

        assert!(!run.reporting());
        assert_eq!(run.status, super::super::state::TaskStatus::Completed);
        assert_eq!(run.schedule.as_ref().unwrap().finish.as_ref().unwrap()["status"], "completed");
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_plugin_change_between_subscribing_and_waiting_is_not_lost() {
    let plugins = Plugins::default();
    let mut changes = plugins.changes();

    plugins.touch();

    // `Notify::notify_waiters` would have dropped a change sent before the wait began.
    tokio::time::timeout(PATIENCE, changes.changed()).await.unwrap().unwrap();

    let later = plugins.changes();

    assert!(!later.has_changed().unwrap());

    plugins.touch();

    assert!(later.has_changed().unwrap());
}

#[cfg(unix)]
#[tokio::test]
async fn an_in_place_restart_wakes_its_watchers() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let live = super::super::Live::new(process);
    let mut restarts = live.restarts();

    assert_eq!(live.restart_generation(), 0);

    live.restart().await.unwrap();

    tokio::time::timeout(PATIENCE, restarts.changed()).await.unwrap().unwrap();

    assert_eq!(live.restart_generation(), 1);

    live.stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn scheduler_recovers_again_after_the_plugin_process_restarts_in_place() {
    let root = test_root("scheduler-plugin-recovery");
    let home = root.join("home");

    fs::create_dir_all(home.join("data/sessions")).unwrap();
    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    let log = root.join("recoveries.log");

    let script = format!(
        r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"protocol":{{"major":0,"minor":1}},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}}}' ;;
        *'"method":"recover"'*) printf '%s\n' recovered >> '{}'; printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"recovered":0}}}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"items":[]}}}}' ;;
        *'"method":"claim"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"item":null}}}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"ok":true}}}}'; exit 0 ;;
    esac
done
"#,
        log.display()
    );

    let process = Process::start_with("sh", ["-c", script.as_str()]).await.unwrap();
    let plugins = registry([process]).await;

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    let stop = Arc::new(Stop::new());
    let scheduler_plugins = plugins.clone();
    let scheduler_stop = Arc::clone(&stop);
    let scheduler_home = home.clone();
    let scheduler_root = root.clone();
    let scheduler_sessions = Arc::clone(&sessions);

    let run = tokio::spawn(async move {
        super::super::run_scheduler(
            scheduler_plugins,
            scheduler_sessions,
            scheduler_stop,
            scheduler_home,
            super::super::Config::default(),
            scheduler_root.join("workspace"),
            "codex".into(),
            "test".into(),
        )
        .await;
    });

    let restarted_plugins = plugins.clone();
    let replacement_stop = Arc::clone(&stop);
    let replacement_log = log.clone();

    let restart = tokio::spawn(async move {
        tokio::time::timeout(PATIENCE, async {
            loop {
                if fs::read_to_string(&replacement_log)
                    .is_ok_and(|contents| contents.lines().count() >= 1)
                {
                    break;
                }

                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the first scheduler process should be recovered");

        restarted_plugins.get("scheduler").await.unwrap().restart().await.unwrap();

        tokio::time::timeout(PATIENCE, async {
            loop {
                if fs::read_to_string(&replacement_log)
                    .is_ok_and(|contents| contents.lines().count() >= 2)
                {
                    break;
                }

                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the restarted scheduler process should be recovered");

        replacement_stop.signal();
    });

    restart.await.unwrap();
    run.await.unwrap();

    assert_eq!(fs::read_to_string(log).unwrap().lines().count(), 2);

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn scheduler_retries_recovery_after_rpc_and_claim_errors() {
    let root = test_root("scheduler-recovery-rpc-errors");
    let home = root.join("home");

    fs::create_dir_all(home.join("data/sessions")).unwrap();
    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    let log = root.join("scheduler.log");

    let script = format!(
        r#"
recoveries=0
claims=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"protocol":{{"major":0,"minor":1}},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}}}' ;;
        *'"method":"recover"'*)
            recoveries=$((recoveries + 1))
            printf '%s\n' recover >> '{}'
            if [ "$recoveries" = 1 ]; then
                printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"error":{{"code":-32000,"message":"temporary recovery failure"}}}}'
            else
                printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"recovered":0}}}}'
            fi ;;
        *'"method":"reports"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"items":[]}}}}' ;;
        *'"method":"claim"'*)
            claims=$((claims + 1))
            printf '%s\n' claim >> '{}'
            if [ "$claims" = 1 ]; then
                printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"error":{{"code":-32000,"message":"temporary claim failure"}}}}'
            else
                printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"item":null}}}}'
            fi ;;
        *'"method":"shutdown"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"ok":true}}}}'; exit 0 ;;
    esac
done
"#,
        log.display(),
        log.display()
    );

    let process = Process::start_with("sh", ["-c", script.as_str()]).await.unwrap();
    let plugins = registry([process]).await;

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    let stop = Arc::new(Stop::new());
    let scheduler_plugins = plugins.clone();
    let scheduler_stop = Arc::clone(&stop);
    let scheduler_home = home.clone();
    let scheduler_root = root.clone();

    let run = tokio::spawn(async move {
        super::super::run_scheduler(
            scheduler_plugins,
            sessions,
            scheduler_stop,
            scheduler_home,
            super::super::Config::default(),
            scheduler_root.join("workspace"),
            "codex".into(),
            "test".into(),
        )
        .await;
    });

    tokio::time::timeout(PATIENCE, async {
        loop {
            if fs::read_to_string(&log).is_ok_and(|contents| contents.lines().count() >= 5) {
                break;
            }

            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("scheduler should recover after recovery and claim errors");

    stop.signal();
    run.await.unwrap();

    assert_eq!(
        fs::read_to_string(log).unwrap().lines().collect::<Vec<_>>(),
        ["recover", "recover", "claim", "recover", "claim"]
    );

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_scheduler_that_asks_for_recovery_recovers_before_its_next_claim() {
    let root = test_root("scheduler-recovery-request");
    let home = root.join("home");

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(home.join("data/sessions")).unwrap();
    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    let log = root.join("scheduler.log");

    // A scheduler process that has not recovered yet answers a claim by asking for recovery.
    let script = format!(
        r#"
claims=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"protocol":{{"major":0,"minor":1}},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}}}' ;;
        *'"method":"recover"'*) printf '%s\n' recover >> '{log}'; printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"recovered":0}}}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"items":[]}}}}' ;;
        *'"method":"claim"'*)
            claims=$((claims + 1))
            printf '%s\n' claim >> '{log}'
            if [ "$claims" = 1 ]; then
                printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"item":null,"recover":true}}}}'
            else
                printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"item":null}}}}'
            fi ;;
        *'"method":"shutdown"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"ok":true}}}}'; exit 0 ;;
    esac
done
"#,
        log = log.display(),
    );

    let process = Process::start_with("sh", ["-c", script.as_str()]).await.unwrap();
    let plugins = registry([process]).await;

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    let stop = Arc::new(Stop::new());

    let run = tokio::spawn(super::super::run_scheduler(
        plugins.clone(),
        sessions,
        Arc::clone(&stop),
        home.clone(),
        super::super::Config::default(),
        root.join("workspace"),
        "codex".into(),
        "test".into(),
    ));

    tokio::time::timeout(PATIENCE, async {
        loop {
            if fs::read_to_string(&log).is_ok_and(|contents| contents.lines().count() >= 4) {
                break;
            }

            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the scheduler should be recovered again and then claimed from");

    stop.signal();
    run.await.unwrap();

    let calls = fs::read_to_string(log).unwrap();

    assert_eq!(calls.lines().take(4).collect::<Vec<_>>(), ["recover", "claim", "recover", "claim"]);

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn scheduled_workspace_locks_serialize_shared_paths_only() {
    let root = test_root("scheduled-workspace-locks");

    fs::create_dir_all(root.join("shared")).unwrap();
    fs::create_dir_all(root.join("other")).unwrap();

    let locks = Arc::new(super::super::AsyncMutex::new(super::super::HashMap::new()));
    let first = super::super::lock_workspace(&locks, root.join("shared")).await;

    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(20),
            super::super::lock_workspace(&locks, root.join("shared")),
        )
        .await
        .is_err()
    );

    let other =
        tokio::time::timeout(PATIENCE, super::super::lock_workspace(&locks, root.join("other")))
            .await
            .expect("a different workspace should remain available");

    drop(first);
    drop(other);

    let second =
        tokio::time::timeout(PATIENCE, super::super::lock_workspace(&locks, root.join("shared")))
            .await
            .expect("the shared workspace should become available after release");

    drop(second);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn scheduled_tasks_use_the_captured_directory_as_their_workspace_root() {
    let root = test_root("scheduled-captured-workspace");
    let configured = root.join("configured");
    let captured = root.join("repos/personal/krabb");

    fs::create_dir_all(&configured).unwrap();
    fs::create_dir_all(&captured).unwrap();

    let workspace = super::super::scheduled_workspace(
        &serde_json::json!({"workspace": captured.display().to_string()}),
        &configured,
    )
    .unwrap();

    assert_eq!(workspace, fs::canonicalize(&captured).unwrap());

    assert!(
        super::super::scheduled_workspace(
            &serde_json::json!({"workspace": root.join("missing").display().to_string()}),
            &configured,
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn due_scheduled_tasks_run_concurrently_with_a_bounded_worker_pool() {
    let root = test_root("scheduled-concurrency");
    let home = root.join("home");
    let slow_workspace = root.join("workspace/slow");
    let fast_workspace = root.join("workspace/fast");
    let slow_started = root.join("slow-started");
    let overlap = root.join("overlap");

    fs::create_dir_all(home.join("data/sessions")).unwrap();
    fs::create_dir_all(home.join("logs/schedules")).unwrap();
    fs::create_dir_all(&slow_workspace).unwrap();
    fs::create_dir_all(&fast_workspace).unwrap();

    let scheduler_script = r#"
claimed=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"recover"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"recovered":0}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[]}}' ;;
        *'"method":"report"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"reported":true}}' ;;
        *'"method":"claim"'*)
            if [ "$claimed" = 0 ]; then
                claimed=1
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":{"id":42,"name":"slow-task","text":"slow task","context":{"provider":"codex","model":"test","workspace":"SLOW_WORKSPACE","origin":{"channel":"tui","session":"tui-default"}}}}}'
            elif [ "$claimed" = 1 ]; then
                claimed=2
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":{"id":43,"name":"fast-task","text":"fast task","context":{"provider":"codex","model":"test","workspace":"FAST_WORKSPACE","origin":{"channel":"tui","session":"tui-default"}}}}}'
            else
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":null}}'
            fi ;;
        *'"method":"finish"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"finished":true,"status":"completed"}}' ;;
        *'"method":"cancelled"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"cancelled":false}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#
        .replace("SLOW_WORKSPACE", &slow_workspace.display().to_string())
        .replace("FAST_WORKSPACE", &fast_workspace.display().to_string());

    let scheduler = Process::start_with("sh", ["-c", scheduler_script.as_str()]).await.unwrap();

    let provider_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"],"parallel":4}}' ;;
        *'"method":"generate"'*)
            case "$line" in
                *'Goal:\nslow task'*)
                    touch "SLOW_STARTED"
                    (sleep 2; printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"task_checkpoint","args":{"state":"complete","summary":"Slow task completed.","message":"Slow task completed."}}]}}') &
                    ;;
                *'Goal:\nfast task'*)
                    if [ -e "SLOW_STARTED" ]; then touch "OVERLAP"; fi
                    printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"task_checkpoint","args":{"state":"complete","summary":"Fast task completed.","message":"Fast task completed."}}]}}'
                    ;;
            esac ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#
        .replace("SLOW_STARTED", &slow_started.display().to_string())
        .replace("OVERLAP", &overlap.display().to_string());

    let provider = Process::start_with("sh", ["-c", provider_script.as_str()]).await.unwrap();
    let plugins = registry([scheduler, provider]).await;

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    sessions.lock().unwrap().create("tui-default", "test").unwrap();

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let log_dir = home.join("logs/schedules");
    let overlap_for_signal = overlap.clone();

    let notifier = tokio::spawn(async move {
        let completed = tokio::time::timeout(PATIENCE, async {
            loop {
                if overlap_for_signal.is_file()
                    && log_dir.join("slow-task-42.jsonl").is_file()
                    && log_dir.join("fast-task-43.jsonl").is_file()
                {
                    break;
                }

                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();
        signal.signal();

        assert!(completed, "both due tasks should run while the slow task is in flight");
    });

    let config: super::super::Config =
        toml::from_str("approval='auto'\n[clients.tui]\ntools=true\nshell=true\n").unwrap();

    // Scheduled runs share the task worker, which runs background steps side by side, and the
    // provider answers calls in parallel, as the bundled ones do.
    let worker = tasks_worker(&plugins, &sessions, &stop, &home, &config);

    super::super::run_scheduler(
        plugins.clone(),
        sessions,
        Arc::clone(&stop),
        home.clone(),
        config,
        root.join("workspace"),
        "codex".into(),
        "test".into(),
    )
    .await;

    notifier.await.unwrap();
    worker.abort();

    assert!(overlap.is_file(), "the fast task should start before the slow task finishes");

    assert!(
        fs::read_to_string(home.join("logs/schedules/slow-task-42.jsonl"))
            .unwrap()
            .contains("Slow task completed.")
    );

    assert!(
        fs::read_to_string(home.join("logs/schedules/fast-task-43.jsonl"))
            .unwrap()
            .contains("Fast task completed.")
    );

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

/// The task worker, which runs the scheduled runs a schedule loop claims.
fn tasks_worker(
    plugins: &Plugins,
    sessions: &Arc<Mutex<super::super::state::Store>>,
    stop: &Arc<Stop>,
    home: &Path,
    config: &super::super::Config,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(crate::tasks::run(crate::tasks::Context {
        plugins: plugins.clone(),
        sessions: Arc::clone(sessions),
        stop: Arc::clone(stop),
        home: home.to_owned(),
        config: config.clone(),
        approvals: Arc::new(super::super::AsyncMutex::new(
            super::super::approval::Gate::new().unwrap(),
        )),
    }))
}

#[cfg(unix)]
#[tokio::test]
async fn daemon_runs_approved_schedules_and_reports_to_their_origin() {
    let tool_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let scheduler_script = r#"
claimed=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"recover"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"recovered":0}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[]}}' ;;
        *'"method":"report"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"reported":true}}' ;;
        *'"method":"claim"'*)
            if [ "$claimed" = 0 ]; then
                claimed=1
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":{"id":42,"name":"say-hello","text":"say hello","context":{"provider":"codex","model":"test","workspace":"WORKSPACE","tools":true,"shell":true,"origin":{"channel":"tui","session":"tui-default"}}}}}'
            else
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":null}}'
            fi ;;
        *'"method":"finish"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"finished":true}}' ;;
        *'"method":"cancelled"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"cancelled":false}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let provider_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"generate"'*) case "$line" in *'"name":"shell_run"'*) case "$line" in *'originating conversation metadata is'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"task_checkpoint","args":{"state":"complete","summary":"Shell tool available.","message":"Shell tool available."}}]}}' ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"Origin route was not provided.","stop":"stop"}}' ;; esac ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"Shell tool missing.","stop":"stop"}}' ;; esac ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let root = test_root("scheduled-agent");
    let workspace = root.join("workspace");
    let home = root.join("home");

    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(home.join("data/sessions")).unwrap();
    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    let scheduler_script = scheduler_script.replace("WORKSPACE", &workspace.display().to_string());

    let scheduler = Process::start_with("sh", ["-c", &scheduler_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let tool = Process::start_with("sh", ["-c", tool_script]).await.unwrap();
    let plugins = registry([scheduler, provider, tool]).await;

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    sessions.lock().unwrap().create("tui-default", "test").unwrap();

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let observed_sessions = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let completed = tokio::time::timeout(PATIENCE, async {
                loop {
                    let reported = observed_sessions
                        .lock()
                        .unwrap()
                        .sessions
                        .get("tui-default")
                        .is_some_and(|session| {
                            session.messages.iter().any(|message| {
                                message.content.iter().any(|content| {
                                    matches!(content, Content::Text { text } if text.contains("Scheduled task completed"))
                                })
                            })
                        });

                    if reported {
                        break;
                    }

                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok();
        signal.signal();

        let tasks = format!("{:?}", observed_sessions.lock().unwrap().tasks);

        assert!(completed, "scheduled turn should finish and report to its origin: {tasks}");
    });

    let config: super::super::Config =
        toml::from_str("approval='auto'\n[clients.tui]\ntools=true\nshell=true\n").unwrap();

    // The scheduler only claims; the task worker runs what it claimed.
    let worker = tasks_worker(&plugins, &sessions, &stop, &home, &config);

    super::super::run_scheduler(
        plugins.clone(),
        Arc::clone(&sessions),
        Arc::clone(&stop),
        home.clone(),
        config,
        workspace,
        "codex".into(),
        "test".into(),
    )
    .await;

    notifier.await.unwrap();
    worker.abort();

    let history = fs::read_to_string(home.join("logs/schedules/say-hello-42.jsonl")).unwrap();

    assert!(history.contains("Shell tool available."));

    // The run is an ordinary task with its own ID, which the scheduler has accepted.
    {
        let store = sessions.lock().unwrap();
        let run = store.tasks.values().find(|task| task.schedule.is_some()).unwrap();

        assert!(krabb_core::task::id(&run.id));
        assert_eq!(run.status, super::super::state::TaskStatus::Completed);
        assert_eq!(run.result.as_deref(), Some("Shell tool available."));
        assert!(!run.reporting());
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_scheduled_run_starts_its_provider_and_recalls_its_conversation_memory() {
    let scheduler_script = r#"
claimed=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"recover"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"recovered":0}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[]}}' ;;
        *'"method":"report"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"reported":true}}' ;;
        *'"method":"claim"'*)
            if [ "$claimed" = 0 ]; then
                claimed=1
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":{"id":42,"name":"plant-check","text":"check the plant","context":{"provider":"codex","model":"test","workspace":"WORKSPACE","origin":{"channel":"tui","session":"tui-default"}}}}}'
            else
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"item":null}}'
            fi ;;
        *'"method":"finish"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"finished":true,"status":"completed"}}' ;;
        *'"method":"cancelled"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"cancelled":false}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let memory_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"memory","version":"0.1.0","capabilities":["memory"]}}' ;;
        *'"method":"index"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[{"key":"plant","summary":"The orchid is watered on Mondays.","scope":"tui:tui-default"}]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    // Installed but never loaded: the run has to start it.
    let provider_script = r#"#!/bin/sh
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"generate"'*)
            case "$line" in
                *'watered on Mondays'*) answer='Memory recalled.' ;;
                *) answer='Memory missing.' ;;
            esac
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"task_checkpoint","args":{"state":"complete","summary":"'"$answer"'","message":"'"$answer"'"}}]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let root = test_root("scheduled-provider-memory");
    let workspace = root.join("workspace");
    let home = root.join("home");
    let source = root.join("codex");

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(source.join("bin")).unwrap();

    crate::init_at(&home).unwrap();

    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    fs::write(
        source.join("krabb-plugin.toml"),
        "id='codex'\nversion='0.1.0'\nprotocol={major=0,minor=1}\ncapabilities=['model']\n",
    )
    .unwrap();

    let binary = source.join("bin").join(crate::plugin_name("codex"));

    fs::write(&binary, provider_script).unwrap();

    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    }

    crate::link_at(
        crate::Source {
            id: "codex".into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        },
        false,
        &home,
    )
    .unwrap();

    let scheduler_script = scheduler_script.replace("WORKSPACE", &workspace.display().to_string());

    let scheduler = Process::start_with("sh", ["-c", &scheduler_script]).await.unwrap();
    let memory = Process::start_with("sh", ["-c", memory_script]).await.unwrap();
    let plugins = registry([scheduler, memory]).await;

    assert!(plugins.get("codex").await.is_none());

    let sessions = Arc::new(Mutex::new(
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap(),
    ));

    sessions.lock().unwrap().create("tui-default", "test").unwrap();

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let observed = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let finished = tokio::time::timeout(PATIENCE, async {
            loop {
                let ended = observed.lock().unwrap().tasks.values().any(|task| !task.reporting());

                if ended {
                    break;
                }

                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        let tasks = format!("{:?}", observed.lock().unwrap().tasks);

        assert!(finished, "the scheduled run should finish: {tasks}");
    });

    let config: super::super::Config = toml::from_str("approval='auto'\n").unwrap();
    let worker = tasks_worker(&plugins, &sessions, &stop, &home, &config);

    super::super::run_scheduler(
        plugins.clone(),
        Arc::clone(&sessions),
        Arc::clone(&stop),
        home.clone(),
        config,
        workspace.clone(),
        "codex".into(),
        "test".into(),
    )
    .await;

    notifier.await.unwrap();
    worker.abort();

    let result = {
        let store = sessions.lock().unwrap();

        store.tasks.values().next().and_then(|task| task.result.clone())
    };

    assert_eq!(result.as_deref(), Some("Memory recalled."));
    assert!(plugins.get("codex").await.is_some(), "the run should have started its provider");

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}
