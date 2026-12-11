use super::*;

#[tokio::test]
async fn validates_delivery_actions() {
    assert_eq!(
        super::delivery_action("/tmp/missing", "delivery.retry", "bad id", mock_control).await,
        "Delivery ID is invalid."
    );

    assert_eq!(
        super::approval_action("/tmp", "bad", true, false, mock_control).await,
        "Approval ID is invalid."
    );
}

#[tokio::test]
async fn resolves_pending_approvals_during_a_daemon_turn_and_saves_the_interaction() {
    let mut sequence = 0;
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();

    let response = super::resolve_turn_approval(
        "/tmp/krabb",
        "telegram-7",
        "reservation",
        "/approve",
        &mut sequence,
        Some(&events),
        mock_control,
    )
    .await;

    assert_eq!(response, "Approval accepted.\n");
    assert_eq!(sequence, 2);

    assert_eq!(received.try_recv().ok(), Some(super::EngineEvent::UserSaved("/approve".into())));
}

#[tokio::test]
async fn always_approves_and_reports_the_saved_rule() {
    let mut sequence = 0;

    let response = super::resolve_turn_approval(
        "/tmp/krabb",
        "telegram-7",
        "reservation",
        "/always",
        &mut sequence,
        None,
        mock_control,
    )
    .await;

    assert_eq!(response, "Approval accepted. Krabb will not ask for this again here.\n");
}

#[tokio::test]
async fn resolves_an_id_specific_approval_from_live_turn_input() {
    let mut sequence = 0;
    let command = super::decode_terminal_input(r#""/approve 0123456789abcdef01234567""#);

    let response = super::resolve_turn_approval(
        "/tmp/krabb",
        "telegram-7",
        "reservation",
        &command,
        &mut sequence,
        None,
        mock_control,
    )
    .await;

    assert_eq!(response, "Approval accepted.\n");
    assert_eq!(sequence, 2);
}

const FIRST: &str = "0123456789abcdef01234567";
const SECOND: &str = "1123456789abcdef01234567";
const THIRD: &str = "2123456789abcdef01234567";

static WAITING: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

async fn many_control(
    home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    match method.as_str() {
        "approval.list" => {
            let items = WAITING
                .lock()
                .unwrap()
                .iter()
                .map(|id| json!({"id": id, "target": {"session": "tui-main", "tool": "write"}}))
                .collect::<Vec<_>>();

            Ok(json!({"items": items}))
        }

        "approval.resolve" => {
            let id = params["id"].as_str().unwrap_or_default().to_owned();

            WAITING.lock().unwrap().retain(|waiting| *waiting != id);
            Ok(json!({"resolved": true, "approved": params["approved"]}))
        }

        _ => mock_control(home, method, params).await,
    }
}

#[tokio::test]
async fn several_approvals_are_decided_one_by_one_in_any_order() {
    *WAITING.lock().unwrap() = vec![FIRST, SECOND, THIRD];

    let decide = |command: String| {
        let mut local = 0;

        async move {
            super::resolve_turn_approval(
                "/tmp/krabb",
                "tui-main",
                "reservation",
                &command,
                &mut local,
                None,
                many_control,
            )
            .await
        }
    };

    assert_eq!(decide(format!("/deny {THIRD}")).await, "Approval denied.\n");
    assert_eq!(decide(format!("/approve {FIRST}")).await, "Approval accepted.\n");
    assert_eq!(*WAITING.lock().unwrap(), vec![SECOND]);
}

#[test]
fn each_pending_approval_names_who_asked_in_words() {
    let value = json!({"items": [
        {"id": FIRST, "target": {
            "session": "telegram-7", "tool": "write", "source": "channels.telegram",
            "requester": "member"
        }},
        {"id": SECOND, "target": {"session": "tui-main", "tool": "shell_run", "source": "clients.tui"}}
    ]});

    let text = super::format_approvals(&value);

    assert!(text.contains("telegram-7, asked by the member in telegram"), "{text}");
    assert!(text.contains("tui-main, asked in tui"), "{text}");
    assert!(!text.contains("channels."), "{text}");
}

async fn busy_append_control(
    home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if method == "session.append_reserved" {
        return Err(krabb_core::Error::Denied(krabb_core::types::SESSION_BUSY.into()));
    }

    mock_control(home, method, params).await
}

async fn offline_control(
    _home: String,
    _method: String,
    _params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    Err(krabb_core::Error::Io(std::io::ErrorKind::ConnectionRefused.into()))
}

#[tokio::test]
async fn resolves_a_turn_approval_even_when_the_busy_session_refuses_its_transcript() {
    let mut sequence = 0;
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();

    let response = super::resolve_turn_approval(
        "/tmp/krabb",
        "telegram-7",
        "reservation",
        "/deny 0123456789abcdef01234567",
        &mut sequence,
        Some(&events),
        busy_append_control,
    )
    .await;

    assert_eq!(response, "Approval denied.\n");
    assert!(received.try_recv().is_err());
}

#[tokio::test]
async fn reports_unavailable_approvals_during_a_turn_without_failing() {
    let mut sequence = 0;

    let response = super::resolve_turn_approval(
        "/tmp/krabb",
        "telegram-7",
        "reservation",
        "/approvals",
        &mut sequence,
        None,
        offline_control,
    )
    .await;

    assert!(response.starts_with("Pending approvals unavailable: "), "{response}");
    assert!(response.ends_with("Try /approvals again in a moment.\n"), "{response}");
    assert_eq!(sequence, 0);
}

#[test]
fn sentence_capitalizes_errors() {
    assert_eq!(super::sentence("connection failed.".into()), "Connection failed");

    assert_eq!(super::sentence("Denied: Session was not found.".into()), "Session not found");

    assert_eq!(
        super::sentence("Denied: Denied: Codex request failed.".into()),
        "Codex request failed"
    );

    assert_eq!(super::sentence("Denied: Session already exists.".into()), "Session already exists");
}
