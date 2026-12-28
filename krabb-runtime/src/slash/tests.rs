use super::*;

struct Fixture {
    root: PathBuf,
    plugins: Plugins,
    sessions: Arc<Mutex<state::Store>>,
    cancels: Arc<Mutex<BTreeMap<String, Arc<Cancellation>>>>,
    approvals: Arc<AsyncMutex<approval::Gate>>,
    stop: Stop,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = crate::tests::test_root(label);
        let store = state::Store::load(root.join("data/sessions/index.json")).unwrap();

        Self {
            root,
            plugins: Plugins::default(),
            sessions: Arc::new(Mutex::new(store)),
            cancels: Arc::default(),
            approvals: Arc::new(AsyncMutex::new(approval::Gate::new().unwrap())),
            stop: Stop::new(),
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            plugins: &self.plugins,
            sessions: &self.sessions,
            cancels: &self.cancels,
            approvals: &self.approvals,
            stop: &self.stop,
            provider: "openai",
            model: "default-model",
            call: 1,
            answering: false,
            home: Some(&self.root),
        }
    }

    fn conversation(&self, id: &str, messages: usize) {
        let mut store = self.sessions.lock().unwrap();

        store.ensure_channel(id, "default-model").unwrap();
        store.route(id, "telegram", "7", None, true).unwrap();

        for index in 0..messages {
            store
                .push(
                    id,
                    Message {
                        id: format!("{id}-{index}"),
                        session: id.into(),
                        role: Role::User,
                        sender: Some("7".into()),
                        content: vec![Content::Text { text: "hello".into() }],
                    },
                )
                .unwrap();
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn caller<'a>(session: &'a str, origin: Origin) -> Caller<'a> {
    Caller {
        integration: "telegram",
        chat: "7",
        thread: None,
        session,
        sender: Some("7"),
        tools: false,
        owner: false,
        private: true,
        origin,
        grant: crate::access::event_grant(
            &crate::Config::default(),
            "telegram",
            &serde_json::json!({"sender": "7", "chat": "7"}),
        ),
    }
}

async fn send(fixture: &Fixture, caller: &Caller<'_>, text: &str) -> String {
    run(&fixture.host(), caller, krabb_core::slash::parse(text).unwrap()).await.unwrap().text()
}

#[tokio::test]
async fn help_lists_only_commands_this_caller_can_use() {
    let fixture = Fixture::new("slash-help");

    let text = send(&fixture, &caller("telegram-7", Origin::Text), "/help").await;

    for shown in ["/status", "/session", "/task", "/plugin", "plain words"] {
        assert!(text.contains(shown), "{shown}: {text}");
    }

    for hidden in ["/model", "/memory", "/data", "/schedule"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }

    let usage = send(&fixture, &caller("telegram-7", Origin::Text), "/help session").await;

    assert!(usage.starts_with("Usage:\n├─ /session\n│  └─ Show this conversation"), "{usage}");
    assert!(usage.contains("\n├─ /session new\n│  └─ Start a new conversation."), "{usage}");

    let unknown = send(&fixture, &caller("telegram-7", Origin::Text), "/krabb nope").await;

    assert!(unknown.starts_with("Unknown command nope."));

    let refused = send(&fixture, &caller("telegram-7", Origin::Text), "/memory tea").await;

    assert!(refused.contains("not available here"));
}

#[tokio::test]
async fn status_and_model_stay_scoped_to_the_conversation() {
    let fixture = Fixture::new("slash-model");
    let caller = caller("telegram-7", Origin::Text);

    assert!(send(&fixture, &caller, "/status").await.contains("new conversation"));

    let shown = model(&fixture.host(), &caller, "").await.unwrap();

    assert!(shown.contains("openai / default-model"));

    let changed = model_change(&fixture, &caller, "gpt-test").await;

    assert!(changed.contains("now uses openai / gpt-test"));
    assert_eq!(fixture.sessions.lock().unwrap().sessions["telegram-7"].model, "gpt-test");
    assert!(send(&fixture, &caller, "/status").await.contains("openai / gpt-test"));
    assert!(model_change(&fixture, &caller, "two words").await.starts_with("Send /model"));
    assert!(model(&fixture.host(), &caller, "list").await.unwrap().contains("not running"));
}

#[tokio::test]
async fn a_new_chat_without_room_is_told_so_when_it_switches_the_model() {
    let fixture = Fixture::new("slash-crowded");

    for index in 0..state::LIMIT {
        fixture.conversation(&format!("telegram-other-{index}"), 1);
    }

    let reply = model_change(&fixture, &caller("telegram-7", Origin::Text), "gpt-test").await;

    assert!(reply.contains("no room"), "{reply}");
}

async fn model_change(fixture: &Fixture, caller: &Caller<'_>, name: &str) -> String {
    model(&fixture.host(), caller, name).await.unwrap()
}

#[tokio::test]
async fn new_conversations_archive_history_and_wait_for_running_replies() {
    let fixture = Fixture::new("slash-new");
    let text = caller("telegram-7", Origin::Text);

    assert!(send(&fixture, &text, "/session new").await.contains("already a new"));

    fixture.conversation("telegram-7", 2);
    fixture.sessions.lock().unwrap().set_status("telegram-7", "working").unwrap();

    assert_eq!(send(&fixture, &text, "/session new").await, WORKING);

    fixture.sessions.lock().unwrap().set_status("telegram-7", "idle").unwrap();

    assert!(send(&fixture, &text, "/session").await.contains("2 messages"));
    assert!(send(&fixture, &text, "/session new").await.starts_with("Started a new"));

    let store = fixture.sessions.lock().unwrap();
    let archive = store.sessions.values().find(|session| session.archived).unwrap();

    assert_eq!(archive.messages.len(), 2);
    assert!(store.sessions["telegram-7"].messages.is_empty());
    assert_eq!(store.sessions["telegram-7"].chat.as_deref(), Some("7"));
}

#[tokio::test]
async fn a_new_conversation_after_a_cancelled_reply_hears_the_next_message() {
    let fixture = Fixture::new("slash-cancelled");
    let text = caller("telegram-7", Origin::Text);

    fixture.conversation("telegram-7", 1);

    let question = Message {
        id: "question".into(),
        session: "telegram-7".into(),
        role: Role::User,
        sender: Some("7".into()),
        content: vec![Content::Text { text: "hello".into() }],
    };

    {
        let mut store = fixture.sessions.lock().unwrap();

        store.begin("telegram-7", question).unwrap();
        store.interrupt_foreground("telegram-7").unwrap();
    }

    assert_eq!(send(&fixture, &text, "/session new").await, ENDING);

    fixture.sessions.lock().unwrap().clear("telegram-7", "cancelled").unwrap();

    assert!(send(&fixture, &text, "/session new").await.starts_with("Started a new"));
    assert!(!fixture.sessions.lock().unwrap().cancelling("telegram-7").unwrap());
}

#[tokio::test]
async fn a_conversation_without_room_for_its_archive_keeps_its_history() {
    let fixture = Fixture::new("slash-full");
    let text = caller("telegram-7", Origin::Text);

    fixture.conversation("telegram-7", 2);

    for index in 1..state::LIMIT {
        fixture.conversation(&format!("telegram-other-{index}"), 0);
    }

    assert_eq!(send(&fixture, &text, "/session new").await, NO_ARCHIVE);
    assert_eq!(fixture.sessions.lock().unwrap().sessions["telegram-7"].messages.len(), 2);
}

#[tokio::test]
async fn a_failed_command_answers_instead_of_stopping_the_channel() {
    let fixture = Fixture::new("slash-failed");
    let policy = ChannelConfig { allow: Some(vec!["7".into()]), ..Default::default() };

    fixture.conversation("telegram-7", 1);

    // Every name the archive could get is taken, so archiving fails. They are counted from one
    // clock reading and not saved, because a slow disk would leave gaps between them.
    {
        let mut store = fixture.sessions.lock().unwrap();
        let start = unix_seconds();

        for second in 0..60 {
            let mut taken = store.sessions["telegram-7"].clone();

            taken.id = format!("telegram-7-{}", start + second);
            taken.messages.clear();
            store.sessions.insert(taken.id.clone(), taken);
        }
    }

    let event = serde_json::json!({"id": 41, "chat": 7, "sender": 7, "private": true,
        "text": "/session new"});

    let command =
        channel(&fixture.host(), "telegram", &event, &policy, ApprovalMode::Prompt).await.unwrap();

    assert!(matches!(command, Command::Handled));
    assert_eq!(fixture.sessions.lock().unwrap().outbox[0].text, FAILED);
}

#[tokio::test]
async fn the_model_can_only_defer_a_new_conversation() {
    let fixture = Fixture::new("slash-tool");
    let tool = caller("telegram-7", Origin::Tool);

    fixture.conversation("telegram-7", 1);

    let args = serde_json::json!({"name": "session", "arguments": "new"});

    assert!(call(&fixture.host(), &tool, &args).await.unwrap().contains("after this reply"));

    {
        let mut store = fixture.sessions.lock().unwrap();

        store.set_status("telegram-7", "working").unwrap();
        settle(&mut store, "telegram-7").unwrap();

        assert_eq!(store.sessions["telegram-7"].messages.len(), 1);

        store.set_status("telegram-7", "idle").unwrap();
        settle(&mut store, "telegram-7").unwrap();

        assert!(store.sessions["telegram-7"].messages.is_empty());
    }

    let cancel = serde_json::json!({"name": "session", "arguments": "cancel"});

    assert!(call(&fixture.host(), &tool, &cancel).await.unwrap().contains("/session cancel"));

    let client = Caller { integration: krabb_core::client::TUI, ..caller("tui-1", Origin::Tool) };

    fixture.conversation("tui-1", 1);

    assert!(call(&fixture.host(), &client, &args).await.unwrap().contains("/new"));

    let schedules = serde_json::json!({"name": "schedule"});

    let reply = call(&fixture.host(), &client, &schedules).await.unwrap();

    assert!(reply.starts_with("/schedule is not available"), "{reply}");

    for invalid in [
        serde_json::json!({"name": "launch"}),
        serde_json::json!({"name": "model", "arguments": "a\nb"}),
    ] {
        assert!(call(&fixture.host(), &tool, &invalid).await.is_err());
    }

    let names = spec().schema["properties"]["name"]["enum"].clone();

    assert!(names.as_array().unwrap().iter().any(|name| name == "session"));
}

#[tokio::test]
async fn clearing_history_needs_the_same_sender_to_repeat_a_fresh_code() {
    let fixture = Fixture::new("slash-clear");
    let text = caller("telegram-9", Origin::Text);

    assert!(send(&fixture, &text, "/session clear").await.contains("no history"));

    fixture.conversation("telegram-9", 2);

    let prompt = send(&fixture, &text, "/session clear").await;
    let code = prompt.split("/session clear ").nth(1).unwrap()[..4].to_owned();

    assert!(send(&fixture, &text, "/session clear 99999").await.contains("cannot be undone"));

    let fresh = send(&fixture, &text, "/session clear").await;
    let code = fresh.split("/session clear ").nth(1).map_or(code, |rest| rest[..4].to_owned());

    let other = Caller { sender: Some("8"), ..caller("telegram-9", Origin::Text) };

    assert!(send(&fixture, &other, &format!("/session clear {code}")).await.contains("undone"));

    let tool = caller("telegram-9", Origin::Tool);
    let args = serde_json::json!({"name": "session", "arguments": format!("clear {code}")});

    assert!(call(&fixture.host(), &tool, &args).await.unwrap().contains("undone"));
    assert_eq!(fixture.sessions.lock().unwrap().sessions["telegram-9"].conversation().count(), 2);

    let fresh = send(&fixture, &text, "/session clear").await;
    let code = fresh.split("/session clear ").nth(1).unwrap()[..4].to_owned();

    assert_eq!(
        send(&fixture, &text, &format!("/session clear  {code} ")).await,
        "Deleted this conversation's history."
    );

    assert_eq!(fixture.sessions.lock().unwrap().sessions["telegram-9"].conversation().count(), 0);
}

#[tokio::test]
async fn read_only_commands_describe_this_conversation() {
    let fixture = Fixture::new("slash-read");
    let text = caller("telegram-5", Origin::Text);

    assert!(send(&fixture, &text, "/session cancel").await.starts_with("Nothing is running"));
    assert!(send(&fixture, &text, "/workspace").await.contains("shared workspace"));
    assert!(send(&fixture, &text, "/approvals").await.starts_with("Nothing is waiting"));
    assert_eq!(send(&fixture, &text, "/plugin").await, "No plugins are active.");
    assert!(send(&fixture, &text, "/task").await.contains("no unfinished tasks"));
    assert!(send(&fixture, &text, "/session bogus").await.starts_with("Usage:\n├─ /session"));

    let tool = caller("telegram-5", Origin::Tool);

    for action in ["approve task-1", "deny task-1"] {
        let args = serde_json::json!({"name": "task", "arguments": action});

        assert!(call(&fixture.host(), &tool, &args).await.unwrap().starts_with("Only the user"));
    }

    fixture.conversation("telegram-5", 1);
    fixture.sessions.lock().unwrap().set_status("telegram-5", "working").unwrap();

    assert_eq!(send(&fixture, &text, "/session cancel").await, "Stopping the current reply.");
    assert!(cancellation(&fixture.cancels, "telegram-5").requested());
}

#[tokio::test]
async fn channel_commands_reply_once_without_reaching_the_model() {
    let fixture = Fixture::new("slash-channel");
    let policy = ChannelConfig { allow: Some(vec!["7".into()]), ..Default::default() };

    let event = serde_json::json!({"id": 41, "chat": 7, "sender": 7, "private": true,
        "text": "/status"});

    fixture.conversation("telegram-7", 1);

    let host = fixture.host();

    assert!(matches!(
        channel(&host, "telegram", &event, &policy, ApprovalMode::Prompt).await.unwrap(),
        Command::Handled
    ));

    assert!(matches!(
        channel(&host, "telegram", &event, &policy, ApprovalMode::Prompt).await.unwrap(),
        Command::Handled
    ));

    {
        let store = fixture.sessions.lock().unwrap();

        assert_eq!(store.outbox.len(), 1);
        assert_eq!(
            store.outbox[0].text,
            format!(
                "Krabb {VERSION}\n```\n├─ Intelligence: openai / default-model\n└─ \
                 Conversation: idle, 1 message\n```"
            )
        );

        assert_eq!((store.outbox[0].chat.as_str(), store.outbox[0].private), ("7", true));
    }

    for text in ["hello", "/task", "/usr/bin"] {
        let event = serde_json::json!({"id": 42, "chat": 7, "text": text});

        assert!(matches!(
            channel(&host, "telegram", &event, &policy, ApprovalMode::Prompt).await.unwrap(),
            Command::Pass
        ));
    }

    let anonymous = serde_json::json!({"chat": 7, "text": "/help"});

    assert!(channel(&host, "telegram", &anonymous, &policy, ApprovalMode::Prompt).await.is_err());
}

const MODEL: &str = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    method = request.get('method')
    result = {}
    if method == 'hello':
        result = {'protocol':{'major':0,'minor':1},'id':'openai','version':'0.1.0',
                  'capabilities':['model']}
    elif method == 'generate':
        if sys.argv[1] == 'hang':
            continue
        if sys.argv[1] == 'fail':
            print(json.dumps({'jsonrpc':'2.0','id':request['id'],
                              'error':{'code':-32000,'message':'Rate limited.'}}), flush=True)
            continue
        if 'Summarize the conversation' in json.dumps(request['params']):
            result = {'text':'Keep the user goals.','stop':'stop'}
        elif sys.argv[1] == 'garbage':
            result = {'text':'I would rather not.','stop':'stop'}
        elif sys.argv[1] == 'retry' and 'Reply again' not in json.dumps(request['params']):
            result = {'text':'I would rather not.','stop':'stop'}
        elif sys.argv[1] in ('hatch', 'retry'):
            wishes = request['params']['messages'][1]['content'][0]['text']
            name = 'Pinch' if 'Pinch' in wishes else 'Krabb'
            text = ('=== KRAB.md ===\n# Personality Instructions\n\nYou are ' + name +
                    '.\n=== KLAW.md ===\n# Behavioral Instructions\n\nAsk first.\n'
                    '=== SUMMARY ===\nYou are now ' + name + '.')
            result = {'text':text,'stop':'stop'}
        else:
            result = {'text':'Keep the user goals.','stop':'stop'}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
    if method == 'shutdown':
        break
"#;

async fn with_model(fixture: &Fixture) {
    with_mode(fixture, "answer").await;
}

/// Starts the model plugin, retrying a handshake that a loaded CI runner delays.
async fn with_mode(fixture: &Fixture, mode: &str) {
    let mut attempts = 0;

    let process = loop {
        attempts += 1;

        match krabb_core::plugin::Process::start_with("python3", ["-u", "-c", MODEL, mode]).await {
            Ok(process) => break process,

            Err(krabb_core::Error::Handshake(reason)) if reason == "timeout" && attempts < 3 => {}
            Err(error) => panic!("the model plugin did not start: {error}"),
        }
    };

    fixture.plugins.insert(Live::new(process)).await;
}

fn exchange(fixture: &Fixture, session: &str, index: usize, reply: Vec<Message>) {
    let mut store = fixture.sessions.lock().unwrap();

    store.ensure_channel(session, "default-model").unwrap();

    store
        .push(
            session,
            Message {
                id: format!("user-{index}"),
                session: session.into(),
                role: Role::User,
                sender: Some("7".into()),
                content: vec![Content::Text { text: format!("question {index}") }],
            },
        )
        .unwrap();

    for message in reply {
        store.push(session, message).unwrap();
    }
}

fn answer(session: &str, id: &str, role: Role, content: Content) -> Message {
    Message { id: id.into(), session: session.into(), role, sender: None, content: vec![content] }
}

fn text_answer(session: &str, index: usize) -> Vec<Message> {
    let text = Content::Text { text: format!("answer {index}") };

    vec![answer(session, &format!("assistant-{index}"), Role::Assistant, text)]
}

#[tokio::test]
async fn status_reports_context_usage() {
    let fixture = Fixture::new("slash-usage");
    let caller = caller("telegram-7", Origin::Text);

    fixture.conversation("telegram-7", 1);
    fixture
        .sessions
        .lock()
        .unwrap()
        .set_context_usage(
            "telegram-7",
            krabb_core::types::ContextUsage { used: 42_500, limit: 128_000 },
        )
        .unwrap();

    let status = send(&fixture, &caller, "/status").await;

    assert!(status.contains("Context: 42k of 128k tokens (33%)"), "{status}");
    assert_eq!(tokens(999), "999");
}

#[tokio::test]
async fn compact_summarizes_older_turns_and_keeps_history() {
    let fixture = Fixture::new("slash-compact");
    let session = "telegram-7";
    let text = caller(session, Origin::Text);

    assert_eq!(compact(&fixture.host(), &text).await.unwrap(), SHORT);

    for index in 0..4 {
        exchange(&fixture, session, index, text_answer(session, index));
    }

    assert!(compact(&fixture.host(), &text).await.unwrap().contains("not running"));

    with_model(&fixture).await;

    let tool = caller(session, Origin::Tool);

    assert!(compact(&fixture.host(), &tool).await.unwrap().starts_with("Tell the user"));

    let reply = compact(&fixture.host(), &text).await.unwrap();

    assert!(reply.starts_with("Summarized 4 earlier messages"), "{reply}");

    {
        let store = fixture.sessions.lock().unwrap();
        let session = &store.sessions[session];
        let context = session.context();

        assert_eq!(session.messages.len(), 8);
        assert_eq!(context.len(), 5);
        assert!(context[0].content[0].render().contains("Keep the user goals."));
        assert_eq!(context[1].id, "user-2");
    }

    assert!(compact(&fixture.host(), &text).await.unwrap().contains("already compacted"));

    for status in ["working"] {
        fixture.sessions.lock().unwrap().sessions.get_mut(session).unwrap().status = status.into();

        assert_eq!(compact(&fixture.host(), &text).await.unwrap(), WORKING);
    }

    fixture.sessions.lock().unwrap().sessions.get_mut(session).unwrap().status = "cancelled".into();

    assert!(
        compact(&fixture.host(), &text).await.unwrap().contains("already compacted"),
        "a cancelled reply leaves the conversation idle"
    );
}

#[tokio::test]
async fn compact_answers_failures_and_yields_to_shutdown() {
    let fixture = Fixture::new("slash-compact-failure");
    let session = "telegram-7";
    let text = caller(session, Origin::Text);

    for index in 0..4 {
        exchange(&fixture, session, index, text_answer(session, index));
    }

    with_mode(&fixture, "fail").await;

    let busy = Host { answering: true, ..fixture.host() };
    let compacting = krabb_core::slash::parse("/compact").unwrap();

    assert!(
        run(&busy, &text, compacting).await.unwrap().text().contains("busy with another message")
    );

    assert!(compact(&fixture.host(), &text).await.unwrap().starts_with("Summarizing failed"));

    with_mode(&fixture, "hang").await;

    let host = fixture.host();
    let pending = compact(&host, &text);

    tokio::pin!(pending);

    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), &mut pending).await.is_err()
    );

    fixture.stop.signal();

    let reply =
        tokio::time::timeout(std::time::Duration::from_secs(5), pending).await.unwrap().unwrap();

    assert!(reply.starts_with("Summarizing failed"), "{reply}");

    let store = fixture.sessions.lock().unwrap();

    assert!(store.sessions[session].compacted_context.is_none());
}

#[tokio::test]
async fn again_reasks_text_questions_once_and_never_repeats_tools() {
    let fixture = Fixture::new("slash-again");
    let session = "telegram-7";
    let policy = ChannelConfig { allow: Some(vec!["7".into()]), ..Default::default() };

    let event =
        |id: u64, text: &str| serde_json::json!({"id": id, "chat": 7, "sender": 7, "text": text});

    let host = fixture.host();

    let mode = ApprovalMode::Prompt;

    assert!(matches!(
        channel(&host, "telegram", &event(1, "hello"), &policy, mode).await.unwrap(),
        Command::Pass
    ));

    assert!(matches!(
        channel(&host, "telegram", &event(2, "/again"), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    let pending = {
        let mut store = fixture.sessions.lock().unwrap();

        assert!(store.outbox.iter().any(|delivery| delivery.text.contains("not available")));
        store.outbox.remove(0)
    };

    with_model(&fixture).await;
    exchange(&fixture, session, 0, text_answer(session, 0));
    exchange(&fixture, session, 1, text_answer(session, 1));
    fixture.sessions.lock().unwrap().outbox.push(pending);

    assert!(matches!(
        channel(&host, "telegram", &event(9, "/again"), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    {
        let mut store = fixture.sessions.lock().unwrap();

        assert_eq!(store.sessions[session].messages.len(), 4, "an undelivered reply blocks it");
        assert_eq!(store.outbox.last().unwrap().text, AGAIN_WORKING);
        store.outbox.clear();
    }

    for _ in 0..2 {
        let outcome = channel(&host, "telegram", &event(3, "/again"), &policy, mode).await.unwrap();

        assert!(matches!(outcome, Command::Ask(question) if question == "question 1"));
        assert_eq!(fixture.sessions.lock().unwrap().sessions[session].messages.len(), 2);
    }

    assert!(matches!(
        channel(&host, "telegram", &event(3, "/again"), &policy, mode).await.unwrap(),
        Command::Ask(_)
    ));

    assert!(fixture.sessions.lock().unwrap().outbox.iter().all(|item| item.text != "question 1"));

    fixture.sessions.lock().unwrap().sessions.get_mut(session).unwrap().status = "working".into();

    assert!(matches!(
        channel(&host, "telegram", &event(5, "/again"), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    assert_eq!(fixture.sessions.lock().unwrap().sessions[session].messages.len(), 2);

    {
        let mut store = fixture.sessions.lock().unwrap();

        store.outbox.clear();
        store.sessions.get_mut(session).unwrap().status = "idle".into();
    }

    let call = answer(
        session,
        "assistant-2",
        Role::Assistant,
        Content::ToolCall {
            name: "write".into(),
            args: serde_json::json!({}),
            id: None,
            thought_signature: None,
        },
    );

    let result = answer(session, "tool-2", Role::Tool, Content::Text { text: "Written.".into() });

    exchange(&fixture, session, 2, vec![call, result]);

    assert!(matches!(
        channel(&host, "telegram", &event(4, "/again"), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    let store = fixture.sessions.lock().unwrap();

    assert_eq!(store.sessions[session].messages.len(), 5);
    assert!(store.outbox.iter().any(|delivery| delivery.text.contains("used tools")));
}

#[tokio::test]
async fn again_belongs_to_the_asker_and_keeps_its_refusals() {
    let fixture = Fixture::new("slash-again-owner");
    let session = "telegram-7";
    let policy = ChannelConfig { allow: Some(vec!["7".into(), "8".into()]), ..Default::default() };

    let event = |id: u64, sender: u64| {
        serde_json::json!({"id": id, "chat": 7, "sender": sender, "text": "/again",
            "content": [{"kind": "text", "text": "/again"}]})
    };

    let host = fixture.host();
    let mode = ApprovalMode::Prompt;

    with_model(&fixture).await;
    exchange(&fixture, session, 0, text_answer(session, 0));

    assert!(matches!(
        channel(&host, "telegram", &event(1, 8), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    fixture.sessions.lock().unwrap().sessions.get_mut(session).unwrap().status = "working".into();

    assert!(matches!(
        channel(&host, "telegram", &event(2, 7), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    fixture.sessions.lock().unwrap().sessions.get_mut(session).unwrap().status = "idle".into();

    assert!(matches!(
        channel(&host, "telegram", &event(2, 7), &policy, mode).await.unwrap(),
        Command::Handled
    ));

    {
        let store = fixture.sessions.lock().unwrap();

        assert_eq!(store.sessions[session].messages.len(), 2);
        assert!(store.outbox.iter().any(|item| item.text.contains("Only the person who asked")));
    }

    fixture.sessions.lock().unwrap().outbox.clear();

    let mut asked = event(3, 7);

    let Command::Ask(question) = channel(&host, "telegram", &asked, &policy, mode).await.unwrap()
    else {
        panic!("the asker can answer again");
    };

    reask(&mut asked, question);

    assert_eq!(crate::inbound::content(&asked), vec![Content::Text { text: "question 0".into() }]);

    let local = Caller { integration: "tui", ..caller(session, Origin::Text) };

    assert!(send(&fixture, &local, "/again").await.contains("not available"));
    assert!(!send(&fixture, &local, "/help").await.contains("/again"));
}

#[test]
fn again_needs_a_text_question_with_a_reply() {
    let session = "telegram-7";
    let question = |content| answer(session, "user", Role::User, content);
    let reply = answer(session, "reply", Role::Assistant, Content::Text { text: "4".into() });

    assert_eq!(last_exchange(&[]).unwrap_err(), NO_REPLY);

    assert_eq!(
        last_exchange(&[question(Content::Text { text: "2+2?".into() })]).unwrap_err(),
        NO_REPLY
    );

    let image = Content::Image { uri: "data:image/png;base64,AA==".into(), alt: None };

    assert!(last_exchange(&[question(image), reply.clone()]).unwrap_err().contains("text"));

    let notice = Message {
        sender: Some("task".into()),
        ..answer(session, "notice", Role::Assistant, Content::Text { text: "Done.".into() })
    };

    assert!(
        last_exchange(&[question(Content::Text { text: "2+2?".into() }), reply.clone(), notice])
            .unwrap_err()
            .contains("posted after")
    );

    let retry = Message {
        sender: Some(krabb_core::types::SYSTEM.into()),
        ..answer(
            session,
            "task-notice-at-1-task-1-event-2",
            Role::Assistant,
            Content::Text { text: "The request failed.".into() },
        )
    };

    assert!(
        last_exchange(&[question(Content::Text { text: "2+2?".into() }), reply.clone(), retry])
            .unwrap_err()
            .contains("posted after")
    );

    assert_eq!(
        last_exchange(&[question(Content::Text { text: "2+2?".into() }), reply]).unwrap(),
        (0, "2+2?".into())
    );

    let failed = Message {
        sender: Some(krabb_core::types::SYSTEM.into()),
        ..answer(session, "failed", Role::Assistant, Content::Text { text: "Timed out.".into() })
    };

    let parts = Message {
        content: vec![
            Content::Text { text: "Summarize this".into() },
            Content::Text { text: "Attached file: notes.txt".into() },
        ],
        ..question(Content::Text { text: String::new() })
    };

    assert_eq!(
        last_exchange(&[parts, failed]).unwrap(),
        (0, "Summarize this\nAttached file: notes.txt".into()),
        "a failed reply can be answered again"
    );

    let first = question(Content::Text { text: "Here's my config.".into() });
    let second = question(Content::Text { text: "Why does it fail?".into() });
    let reply = answer(session, "reply", Role::Assistant, Content::Text { text: "4".into() });

    assert_eq!(
        last_exchange(&[first.clone(), second.clone(), reply.clone()]).unwrap(),
        (0, "Here's my config.\nWhy does it fail?".into()),
        "messages answered together are asked again together"
    );

    let other = Message { sender: Some("8".into()), ..first };

    assert!(last_exchange(&[other, second, reply]).unwrap_err().contains("several people"));
}

#[tokio::test]
async fn again_during_another_chats_reply_queues_the_question() {
    let fixture = Fixture::new("slash-again-intake");
    let session = "telegram-7";
    let policy = ChannelConfig { allow: Some(vec!["7".into()]), ..Default::default() };
    let host = Host { answering: true, ..fixture.host() };
    let event = serde_json::json!({"id": 5, "chat": 7, "sender": 7, "text": "/again"});

    with_model(&fixture).await;
    exchange(&fixture, session, 0, text_answer(session, 0));

    let channel = fixture.plugins.get("openai").await.unwrap();
    let (mut offset, mut call) = (0, 10);

    let processed = crate::queue_during_turn(
        &channel,
        "telegram",
        "default-model",
        &event,
        &policy,
        &fixture.sessions,
        &mut offset,
        &mut call,
        None,
        Some((&host, ApprovalMode::Prompt)),
    )
    .await
    .unwrap();

    assert!(processed);

    let store = fixture.sessions.lock().unwrap();
    let conversation = &store.sessions[session];

    assert!(conversation.messages.is_empty());
    assert_eq!(conversation.queued.len(), 1);
    assert_eq!(conversation.queued[0].content, vec![Content::Text { text: "question 0".into() }]);
}

fn hatch_caller(session: &str, origin: Origin) -> Caller<'_> {
    Caller { owner: true, ..caller(session, origin) }
}

#[tokio::test]
async fn hatch_needs_the_owner_a_provider_and_the_owners_own_words() {
    let fixture = Fixture::new("slash-hatch-guard");
    let session = "telegram-7";
    let directory = fixture.root.join("data/system");
    let owner = hatch_caller(session, Origin::Text);
    let member = Caller { tools: true, ..caller(session, Origin::Text) };

    std::fs::create_dir_all(&directory).unwrap();

    assert!(send(&fixture, &member, "/hatch be brief").await.contains("not available here"));
    assert!(!send(&fixture, &member, "/help").await.contains("/hatch"));
    assert!(send(&fixture, &owner, "/help").await.contains("/hatch"));
    assert!(send(&fixture, &owner, "/hatch").await.starts_with("Tell me how you'd like me to be"));

    let missing = send(&fixture, &owner, "/hatch be brief").await;

    assert!(missing.contains("needs an intelligence provider"), "{missing}");
    assert!(!missing.contains(&fixture.root.display().to_string()));

    let local = Caller { integration: "tui", ..caller("tui-main", Origin::Text) };
    let missing = send(&fixture, &local, "/hatch be brief").await;

    assert!(missing.contains(&directory.display().to_string()), "{missing}");

    with_model(&fixture).await;

    let tool = send(&fixture, &hatch_caller(session, Origin::Tool), "/hatch be brief").await;

    assert!(tool.contains("personality_change tool"), "{tool}");

    let long = format!("/hatch {}", "x".repeat(crate::hatch::WISH_LIMIT + 1));

    assert!(send(&fixture, &owner, &long).await.contains("at most 2000 characters"));
    assert!(send(&fixture, &owner, "/hatch be brief").await.contains("Nothing changed"));
    assert!(!directory.join("KRAB.md").exists());
}

#[tokio::test]
async fn hatch_rewrites_both_files_and_undo_switches_back() {
    let fixture = Fixture::new("slash-hatch");
    let session = "telegram-7";
    let directory = fixture.root.join("data/system");
    let text = hatch_caller(session, Origin::Text);

    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("KRAB.md"), "# Personality Instructions\n\nYou are Krabb.\n")
        .unwrap();

    with_mode(&fixture, "hatch").await;

    let reply = send(&fixture, &text, "/hatch call yourself Pinch").await;
    let hatched = crate::hatch::read(&directory).unwrap();

    assert_eq!(reply, "You are now Pinch.\nSend /hatch undo to go back.");
    assert_eq!(hatched.krab, "# Personality Instructions\n\nYou are Pinch.\n");
    assert_eq!(hatched.klaw, "# Behavioral Instructions\n\nAsk first.\n");

    let unchanged = send(&fixture, &text, "/hatch call yourself Pinch").await;

    assert_eq!(unchanged, "You are now Pinch. Nothing needed to change.");

    assert!(send(&fixture, &text, "/hatch undo").await.starts_with("I'm back"));

    assert_eq!(
        crate::hatch::read(&directory).unwrap().krab,
        "# Personality Instructions\n\nYou are Krabb.\n"
    );

    assert_eq!(crate::hatch::read(&directory).unwrap().klaw, "");

    assert!(send(&fixture, &text, "/hatch UNDO").await.starts_with("I'm back"));
    assert_eq!(crate::hatch::read(&directory).unwrap(), hatched);
}

#[tokio::test]
async fn hatch_keeps_the_files_when_the_draft_is_unusable() {
    let fixture = Fixture::new("slash-hatch-garbage");
    let directory = fixture.root.join("data/system");
    let text = hatch_caller("telegram-7", Origin::Text);

    std::fs::create_dir_all(&directory).unwrap();
    with_mode(&fixture, "garbage").await;

    let reply = send(&fixture, &text, "/hatch be brief").await;

    assert!(reply.starts_with("The draft is missing === KRAB.md ==="), "{reply}");
    assert!(reply.ends_with("Nothing changed, so try again."), "{reply}");
    assert!(send(&fixture, &text, "/hatch undo").await.contains("no previous personality"));
    assert_eq!(crate::hatch::read(&directory).unwrap(), crate::hatch::Files::default());
}

#[tokio::test]
async fn hatch_answers_file_problems_without_showing_host_paths() {
    let fixture = Fixture::new("slash-hatch-files");
    let directory = fixture.root.join("data/system");
    let owner = hatch_caller("telegram-7", Origin::Text);
    let local = Caller { integration: "tui", ..hatch_caller("tui-main", Origin::Text) };

    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("KLAW.md"), "x".repeat(32 * 1024)).unwrap();
    with_model(&fixture).await;

    let reply = send(&fixture, &owner, "/hatch call me Pinch").await;

    assert!(reply.contains("couldn't be read or saved"), "{reply}");
    assert!(!reply.contains(&fixture.root.display().to_string()));

    let reply = send(&fixture, &local, "/hatch call me Pinch").await;

    assert!(reply.contains("shorten it by hand"), "{reply}");
    assert!(reply.ends_with("Nothing changed."), "{reply}");
    assert!(!directory.join("KRAB.md").exists());
}

#[tokio::test]
async fn only_the_owner_changes_access_from_the_chat_and_confirms_any_risk() {
    let fixture = Fixture::new("slash-access");

    crate::home::init_at(&fixture.root).unwrap();
    crate::save_setting(&fixture.root, "channels.telegram.owner", "7".into()).unwrap();

    let session = "telegram-7";
    let owner = hatch_caller(session, Origin::Text);
    let admin = Caller { tools: true, ..caller(session, Origin::Text) };

    assert!(send(&fixture, &admin, "/access admin loose confirm").await.contains("not available"));

    assert!(
        send(&fixture, &owner, "/access").await.starts_with("Access in telegram: owner standard, ")
    );

    let risky = send(&fixture, &owner, "/access admin loose").await;

    assert!(risky.contains("more than its default"), "{risky}");
    assert!(risky.ends_with("Send /access admin loose confirm to go ahead."), "{risky}");
    assert_eq!(crate::load_config_at(&fixture.root).unwrap().channels["telegram"].roles.len(), 0);

    let model = hatch_caller(session, Origin::Tool);
    let refused = send(&fixture, &model, "/access admin loose confirm").await;

    assert!(refused.starts_with("Only the owner can change access"), "{refused}");
    assert!(send(&fixture, &owner, "/access root loose").await.contains("Unknown role root"));

    let saved = send(&fixture, &owner, "/access admin loose confirm").await;

    assert!(saved.starts_with("Saved channels.telegram.roles.admin."), "{saved}");

    let config = crate::load_config_at(&fixture.root).unwrap();
    let grants = crate::access::command::here(&config, "telegram");

    assert_eq!(grants[1].preset, crate::access::Preset::Loose);
}

#[tokio::test]
async fn the_personality_tool_changes_the_files_after_one_retry() {
    let fixture = Fixture::new("slash-personality");
    let directory = fixture.root.join("data/system");
    let caller = hatch_caller("tui-main", Origin::Tool);
    let changed = std::sync::atomic::AtomicBool::new(false);

    std::fs::create_dir_all(&directory).unwrap();
    with_mode(&fixture, "retry").await;

    let empty = super::personality(&fixture.host(), &caller, "  ", &changed).await;

    assert!(empty.starts_with("Describe the change"), "{empty}");

    let reply =
        super::personality(&fixture.host(), &caller, "Rename yourself Pinch.", &changed).await;

    assert_eq!(reply, "You are now Pinch.\nAsk me to undo it to go back.");

    let saved = crate::hatch::read(&directory).unwrap();

    assert_eq!(saved.krab, "# Personality Instructions\n\nYou are Pinch.\n");

    let again = super::personality(&fixture.host(), &caller, "undo", &changed).await;

    assert!(again.starts_with("The personality already changed in this reply."), "{again}");

    let next = std::sync::atomic::AtomicBool::new(false);
    let same = super::personality(&fixture.host(), &caller, "Rename yourself Pinch.", &next).await;

    assert!(same.ends_with("Nothing needed to change."), "{same}");
    assert!(!next.load(std::sync::atomic::Ordering::Acquire));

    let undone = super::personality(&fixture.host(), &caller, "undo", &next).await;

    assert_eq!(
        undone,
        "I'm back to my previous personality.\nAsk me to undo it again to switch back."
    );
}

#[test]
fn a_long_reply_reaches_a_channel_in_parts_split_between_whole_branches() {
    let reply = (0..60)
        .fold(Reply::new("Active plugins:"), |reply, index| {
            reply.branch(format!("plugin-{index}"), vec!["model, tool, memory, store".into()])
        })
        .note("Send /plugin again later.");

    let parts = pieces(&reply);

    assert!(parts.len() > 1, "{parts:?}");

    for part in &parts {
        assert!(part.chars().count() <= PART, "{part}");
        assert!(part.starts_with("Active plugins:\n```\n"), "{part}");

        // Each part closes its own code block, so no branch spills into the next message.

        assert_eq!(part.matches("```").count(), 2, "{part}");
    }

    let branches = parts.iter().map(|part| part.matches("plugin-").count()).sum::<usize>();

    assert_eq!(branches, 60);
    assert!(parts.last().unwrap().ends_with("```\nSend /plugin again later."));
}

fn update_preview(fixture: &Fixture, preview: Value) {
    update::PREVIEWS.lock().unwrap().insert(fixture.root.clone(), preview);
}

fn update_code(reply: &str) -> String {
    reply.split("send /update ").nth(1).unwrap()[..4].to_owned()
}

#[tokio::test]
async fn only_the_owner_updates_from_a_chat_after_reading_the_preview_and_sending_its_code() {
    let fixture = Fixture::new("slash-update");
    let owner = Caller { owner: true, ..caller("telegram-7", Origin::Text) };
    let member = caller("telegram-7", Origin::Text);

    assert!(send(&fixture, &member, "/update").await.contains("not available here"));

    update_preview(
        &fixture,
        serde_json::json!({
            "status": "preview",
            "to": "9.0.0",
            "plugins": [{"id": "telegram", "from": "0.1.0", "to": "0.2.0"}],
            "widened": ["telegram permissions: adds network"],
            "restart": true,
        }),
    );

    let preview = send(&fixture, &owner, "/update").await;

    assert!(preview.starts_with(&format!("Krabb {VERSION} → 9.0.0 is ready to install.")));
    assert!(preview.contains("telegram: 0.1.0 → 0.2.0"), "{preview}");
    assert!(preview.contains("New access your code approves"), "{preview}");
    assert!(preview.contains("telegram permissions: adds network"), "{preview}");
    assert!(preview.contains("replies pause until it is back"), "{preview}");

    let code = update_code(&preview);
    let wrong = if code == "0000" { "1111" } else { "0000" };

    assert!(send(&fixture, &owner, &format!("/update {wrong}")).await.contains("not valid"));

    // A wrong code leaves the right one waiting, and only its own sender may use it.
    let elsewhere = Caller { owner: true, sender: Some("8"), ..caller("telegram-7", Origin::Text) };

    assert!(send(&fixture, &elsewhere, &format!("/update {code}")).await.contains("not valid"));

    let started = send(&fixture, &owner, &format!("/update {code}")).await;

    assert_eq!(started, "Updating Krabb to 9.0.0. I'll write here when it's done.");
    assert!(send(&fixture, &owner, &format!("/update {code}")).await.contains("not valid"));
    assert!(send(&fixture, &owner, "/update now").await.starts_with("Send /update to see"));
}

#[tokio::test]
async fn the_model_only_points_to_update_and_previews_report_what_they_found() {
    let fixture = Fixture::new("slash-update-model");
    let owner = Caller { owner: true, ..caller("telegram-7", Origin::Text) };
    let model = Caller { owner: true, ..caller("telegram-7", Origin::Tool) };

    let pointed = send(&fixture, &model, "/update").await;

    assert!(pointed.starts_with("Tell the user to send /update"), "{pointed}");

    update_preview(&fixture, serde_json::json!({"action": "update", "status": "current"}));

    assert_eq!(send(&fixture, &owner, "/update").await, format!("Krabb {VERSION} is up to date."));

    update_preview(&fixture, serde_json::json!({"error": "The release could not be downloaded."}));

    assert_eq!(
        send(&fixture, &owner, "/update").await,
        "Krabb could not prepare the update: The release could not be downloaded."
    );

    // A release address's credentials never reach the chat.
    update_preview(
        &fixture,
        serde_json::json!({"error": "Download failed: https://user:token@example.com/krabb"}),
    );

    let redacted = send(&fixture, &owner, "/update").await;

    assert!(redacted.ends_with("https://example.com/krabb"), "{redacted}");

    update_preview(&fixture, serde_json::json!({"status": "preview", "to": "--yes"}));

    assert!(send(&fixture, &owner, "/update").await.ends_with("its preview named no release."));
}

#[test]
fn a_preview_that_printed_no_json_answers_with_its_first_line() {
    assert_eq!(
        update::previewed(b"", b"\nAn update or an import is running.\nmore\n").unwrap_err(),
        "An update or an import is running."
    );

    assert_eq!(update::previewed(b"", b"").unwrap_err(), "the preview gave no answer");
    assert_eq!(update::previewed(b"{\"status\":\"current\"}", b"").unwrap().status, "current");
}

#[tokio::test]
async fn a_group_never_sees_an_update_preview() {
    let fixture = Fixture::new("slash-update-group");
    let group = Caller { owner: true, private: false, ..caller("telegram-g", Origin::Text) };

    update_preview(&fixture, serde_json::json!({"status": "preview", "to": "9.0.0"}));

    assert_eq!(send(&fixture, &group, "/update").await, "Send /update in a private chat with me.");
}

#[test]
fn a_model_list_is_narrowed_and_cut_at_whole_lines() {
    let text = "Maker models (3):\n  a-one - Alpha One\n  a-two - Alpha Two\n  b-one - Beta One";

    assert_eq!(narrowed(text, "", 200), text);

    assert_eq!(
        narrowed(text, "ALPHA", 200),
        "Models with alpha in their name (2):\n  a-one - Alpha One\n  a-two - Alpha Two"
    );

    assert_eq!(
        narrowed(text, "gamma", 200),
        "No model has gamma in its name.\nSend /model list to see the options."
    );

    assert_eq!(
        narrowed(text, "", 45),
        "Showing 2 of 3 models:\n  a-one - Alpha One\n  a-two - Alpha Two\n\
         Send /model list <part of a name> to find others."
    );

    let empty = "No Codex models are available for this account.";

    assert_eq!(narrowed(empty, "", 200), empty);
}
