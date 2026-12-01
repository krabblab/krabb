//! IPC methods a remote-client bridge such as `krabb a2a serve` calls for one remote caller.
//!
//! The bridge holds the daemon's IPC token, but each request also carries the remote caller's
//! own bearer token. The daemon resolves that token to a configured client and acts only as that
//! client, so a caller reaches only its granted agents and only the tasks it started.

use super::*;
use crate::{sharing::Principal, state::TaskStatus};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::remote::{ENDED, MISSING, UNAUTHORIZED, UNGRANTED};

/// The longest context identifier a remote caller may choose.
const CONTEXT_LIMIT: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Caller {
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    token: String,
    agent: String,
    #[serde(default)]
    context: Option<String>,
    id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskQuery {
    token: String,
    task: String,
}

/// The configured client that TOKEN identifies.
fn caller(state: &State, token: &str) -> io::Result<String> {
    crate::remote::client(&state.config.clients, token)
        .map(str::to_owned)
        .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, UNAUTHORIZED))
}

/// The agents the caller may reach, with their names only.
pub(super) fn agents(params: &Value, state: &State) -> io::Result<Value> {
    let request: Caller = serde_json::from_value(params.clone()).map_err(io::Error::other)?;

    let client = caller(state, &request.token)?;

    let names = state.config.clients[&client]
        .agents
        .iter()
        .filter(|name| state.config.agents.contains_key(*name))
        .collect::<Vec<_>>();

    Ok(json!({"client": client, "agents": names}))
}

/// Starts a durable task with one of the caller's agents, in the conversation its context
/// names. A repeated request ID replays the task instead of running it twice.
pub(super) fn send(params: &Value, state: &State) -> io::Result<Value> {
    let request: Send = serde_json::from_value(params.clone()).map_err(io::Error::other)?;
    let client = caller(state, &request.token)?;

    let granted = state.config.clients[&client].agents.contains(&request.agent);

    let Some(agent) = state.config.agents.get(&request.agent).filter(|_| granted) else {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, UNGRANTED));
    };

    let context = match request.context {
        Some(context) if !context.is_empty() && context.len() <= CONTEXT_LIMIT => context,
        Some(_) => return Err(io::Error::other("The context identifier is invalid.")),
        None => crate::remote::generate().map_err(io::Error::other)?,
    };

    let session = session(&client, &request.agent, &context);
    let model = agent.model.clone().unwrap_or_else(|| "unset".into());

    let mut store = state.sessions.lock().map_err(lock)?;

    store.ensure(&session, &model)?;

    // The agent's current model applies to its existing conversations too.
    let stale = store
        .sessions
        .get(&session)
        .is_some_and(|saved| saved.model != model && saved.status != "working");

    // A changed agent model applies to its existing conversations, between turns only.
    if stale {
        store.set_model(&session, &model)?;
    }

    store.set_context(&session, &context)?;

    let submission = tasks::Submission {
        session,
        client,
        plugin: agent.provider.clone(),
        id: request.id,
        text: request.text,
        instructions: agent.instructions.clone(),
    };

    let mut started = tasks::enqueue_in(submission, state, &mut store)?;

    started["context"] = json!(context);

    Ok(started)
}

/// The conversation for one caller, agent, and context. Hashing keeps any context the caller
/// chooses to a valid session ID, and the caller and agent keep conversations apart.
fn session(client: &str, agent: &str, context: &str) -> String {
    let digest = Sha256::digest(format!("{client}\0{agent}\0{context}").as_bytes());
    let hex = digest.iter().take(12).map(|byte| format!("{byte:02x}")).collect::<String>();

    format!("remote-{hex}")
}

/// A task's state and result, for the caller that started it.
pub(super) fn task(params: &Value, state: &State) -> io::Result<Value> {
    let request: TaskQuery = serde_json::from_value(params.clone()).map_err(io::Error::other)?;
    let client = caller(state, &request.token)?;
    let store = state.sessions.lock().map_err(lock)?;
    let task = owned(&store, &client, &request.task)?;

    let text = matches!(task.status, TaskStatus::Reporting | TaskStatus::Completed)
        .then_some(task.result.as_deref())
        .flatten();

    let context =
        store.sessions.get(&task.origin.session).and_then(|session| session.context.clone());

    Ok(json!({"task": task.id, "state": task.status, "text": text, "context": context}))
}

/// Cancels a task for the caller that started it.
pub(super) fn cancel(params: &Value, state: &State) -> io::Result<Value> {
    let request: TaskQuery = serde_json::from_value(params.clone()).map_err(io::Error::other)?;
    let client = caller(state, &request.token)?;

    // The revision is read under the same lock that applies the cancel, so a busy task cannot
    // make it stale.
    tasks::apply(state, &request.task, |store| {
        let task = owned(store, &client, &request.task)?;

        if task.status.terminal() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, ENDED));
        }

        let command = krabb_core::task::Command {
            id: format!("remote-cancel-{}", task.revision),
            action: krabb_core::task::Action::Cancel,
            revision: task.revision,
            instruction: String::new(),
        };

        store.control_task(&request.task, &command)
    })
}

/// The task, only when CLIENT started it.
fn owned<'a>(store: &'a Store, client: &str, id: &str) -> io::Result<&'a crate::state::Task> {
    store
        .tasks
        .get(id)
        .filter(|task| {
            // Only remote conversations: a client ID used locally too keeps its other tasks.
            task.origin.session.starts_with("remote-")
                && task.origin.source() == Principal::Client(client.to_owned())
        })
        .ok_or_else(|| not_found(MISSING))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALPHA: &str = "alpha-token";
    const BETA: &str = "beta-token";

    fn fixture(label: &str) -> State {
        let mut state = super::super::tests::state_at(&format!("remote-{label}"));
        let _ = std::fs::remove_dir_all(&state.home);

        std::fs::create_dir_all(state.home.join("plugins").join("fixture")).unwrap();

        state.sessions = Arc::new(Mutex::new(
            crate::state::Store::load(state.home.join("data/sessions/index.json")).unwrap(),
        ));

        state.config.agents.insert(
            "research".into(),
            crate::remote::Agent {
                provider: "fixture".into(),
                model: None,
                instructions: Some("Cite every source.".into()),
            },
        );

        for (id, token, agents) in
            [("alpha", ALPHA, vec!["research".to_owned()]), ("beta", BETA, vec![])]
        {
            state.config.clients.insert(
                id.into(),
                crate::ClientConfig {
                    agents,
                    token: Some(crate::remote::hash(token)),
                    ..crate::ClientConfig::default()
                },
            );
        }

        state
    }

    fn start(state: &State, token: &str, id: &str) -> io::Result<Value> {
        send(
            &json!({"token": token, "agent": "research", "context": "trip", "id": id,
                "text": "Plan the trip."}),
            state,
        )
    }

    #[test]
    fn an_unknown_token_reaches_nothing() {
        let state = fixture("unknown");

        let refusals = [
            agents(&json!({"token": "guess"}), &state),
            start(&state, "guess", "request-1"),
            task(&json!({"token": "guess", "task": "any"}), &state),
            cancel(&json!({"token": "guess", "task": "any"}), &state),
        ];

        for refusal in refusals {
            assert_eq!(refusal.unwrap_err().to_string(), UNAUTHORIZED);
        }

        assert!(state.sessions.lock().unwrap().tasks.is_empty());
    }

    #[test]
    fn a_client_reaches_only_its_granted_agents_with_their_instructions() {
        let state = fixture("granted");

        assert_eq!(
            agents(&json!({"token": ALPHA}), &state).unwrap()["agents"],
            json!(["research"])
        );

        assert_eq!(agents(&json!({"token": BETA}), &state).unwrap()["agents"], json!([]));
        assert!(start(&state, BETA, "request-1").unwrap_err().to_string().contains("may not"));

        let started = start(&state, ALPHA, "request-1").unwrap();
        let id = started["task"].as_str().unwrap().to_owned();

        assert_eq!(started["context"], "trip");
        assert_eq!(started["status"], "queued");

        let replayed = start(&state, ALPHA, "request-1").unwrap();

        assert_eq!(replayed["task"], id.as_str());
        assert_eq!(replayed["replayed"], true);

        let store = state.sessions.lock().unwrap();
        let saved = &store.tasks[&id];

        assert!(saved.instruction.starts_with("Agent instructions:\nCite every source."));
        assert!(saved.instruction.ends_with("Plan the trip."));
        assert_eq!(store.tasks.len(), 1);
    }

    #[test]
    fn only_the_client_that_started_a_task_can_read_or_cancel_it() {
        let state = fixture("owned");
        let id = start(&state, ALPHA, "request-1").unwrap()["task"].as_str().unwrap().to_owned();

        let query = |token: &str| json!({"token": token, "task": id});

        let current = task(&query(ALPHA), &state).unwrap();

        assert_eq!(
            (current["state"].as_str(), current["context"].as_str()),
            (Some("queued"), Some("trip"))
        );

        for denied in [task(&query(BETA), &state), cancel(&query(BETA), &state)] {
            assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::NotFound);
        }

        cancel(&query(ALPHA), &state).unwrap();

        state.sessions.lock().unwrap().tasks.get_mut(&id).unwrap().status = TaskStatus::Completed;

        assert_eq!(cancel(&query(ALPHA), &state).unwrap_err().to_string(), ENDED);

        state.sessions.lock().unwrap().tasks.get_mut(&id).unwrap().status = TaskStatus::Cancelled;

        let status = state.sessions.lock().unwrap().tasks[&id].status;

        assert!(matches!(status, TaskStatus::Cancelled | TaskStatus::Cancelling), "{status:?}");
    }

    #[test]
    fn each_caller_agent_and_context_has_its_own_valid_conversation() {
        let one = session("alpha", "research", "context-1");

        assert!(crate::valid(&one));
        assert_eq!(one, session("alpha", "research", "context-1"));
        assert_ne!(one, session("beta", "research", "context-1"));
        assert_ne!(one, session("alpha", "writer", "context-1"));
        assert_ne!(one, session("alpha", "research", "context-2"));
        assert!(crate::valid(&session("alpha", "research", &"x".repeat(256))));
    }
}
