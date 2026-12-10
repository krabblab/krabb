use super::*;

#[test]
fn treats_transport_disconnects_as_debug_events() {
    for kind in [
        io::ErrorKind::BrokenPipe,
        io::ErrorKind::ConnectionAborted,
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::UnexpectedEof,
    ] {
        assert!(is_client_disconnect(kind));
    }

    assert!(!is_client_disconnect(io::ErrorKind::TimedOut));

    assert!(!is_client_disconnect(io::ErrorKind::PermissionDenied));
}

#[tokio::test]
async fn rejects_bad_credentials_and_missing_ipc_files() {
    let root = std::env::temp_dir().join(format!("krabb-ipc-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    assert!(super::super::call(&root, "status", json!({})).await.is_err());

    assert_eq!(
        super::super::to_io(krabb_core::Error::Denied("no".into())).kind(),
        std::io::ErrorKind::InvalidData
    );

    assert_eq!(super::super::invalid("bad").kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(super::super::not_found("missing").kind(), std::io::ErrorKind::NotFound);
    assert_eq!(super::super::token().unwrap().len(), 64);
    assert!(super::super::valid(&IpcResponse::ok(1, json!({}))));
    assert!(!super::super::valid(&IpcResponse::ok(2, json!({}))));
}

#[tokio::test]
async fn serves_authenticated_and_rejects_unknown_clients() {
    let root = std::env::temp_dir().join(format!("krabb-ipc-serve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return,
        Err(error) => panic!("listener failed: {error}"),
    };

    let port = listener.local_addr().unwrap().port();

    std::fs::write(root.join("ipc.token"), "secret").unwrap();
    std::fs::write(root.join("ipc.port"), port.to_string()).unwrap();

    let state = Arc::new(State {
        token: "secret".into(),
        sessions: Arc::new(Mutex::new(Store::load(root.join("sessions.json")).unwrap())),
        stop: Arc::new(Stop::new()),
        slots: Arc::new(Semaphore::new(super::super::CLIENTS)),
        cancels: Arc::new(Mutex::new(BTreeMap::new())),
        root: root.clone(),
        home: root.clone(),
        approval_mode: "off".into(),
        pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
        plugins: crate::Plugins::default(),
        config: crate::Config::default(),
        channel: "telegram".into(),
        model: "codex".into(),
    });

    let task_state = Arc::clone(&state);
    let task = tokio::spawn(async move { super::super::serve(listener, task_state).await });

    let status = super::super::call(&root, "status", json!({})).await.unwrap();

    assert_eq!(status["running"], true);

    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (read, mut write) = stream.into_split();

    jsonl::write(&mut write, &IpcRequest::call(2, "wrong", "status", json!({}))).await.unwrap();

    let mut read = BufReader::new(read);
    let response: IpcResponse = jsonl::read(&mut read, FRAME).await.unwrap().unwrap();

    assert_eq!(response.error.unwrap().code, 401);

    state.stop.signal();
    task.await.unwrap().unwrap();

    let _ = std::fs::remove_dir_all(root);
}
