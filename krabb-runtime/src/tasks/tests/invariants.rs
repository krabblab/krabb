//! Random sequences of what can happen to a task: what a person asks, what its worker, its
//! schedule, and a remote operation report, and restarts. Whatever the order, the rules below
//! hold. Two moves have their own tests: a foreground reply that completes as it is delivered,
//! and a task blocked because its saved input is gone.

use super::*;

use krabb_core::{
    failure::{Failure, Kind},
    operation::{self, Start},
    task::{Action, Command, Run, defer},
};

const SEQUENCES: u64 = 120;
const LENGTH: usize = 30;

/// Where a task comes from, which decides what may happen to it.
const KINDS: [Origin; 3] = [Origin::Background, Origin::Foreground, Origin::Schedule];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Background,
    Foreground,
    Schedule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Control(Action),
    Defer,
    ReleaseDeferred,
    Claim,
    Checkpoint(TaskStatus),
    Publish,
    Retry,
    Mutate,
    Interrupt,
    AskApproval,
    ProposeApproval,
    EscalateApproval,
    WithdrawApproval,
    StartApproval,
    SettleApproval,
    CancelConversation,
    InterruptForeground,
    PromoteForeground,
    EndOrphans,
    Prepare,
    Reject,
    Receive(operation::State),
    Collect,
    LoseReceipt,
    FailPoll,
    Exceed,
    FinishStop,
    EndBlocked,
    Recover,
    Restart,
}

const EVENTS: [Event; 47] = [
    Event::Control(Action::Pause),
    Event::Control(Action::Resume),
    Event::Control(Action::Resume),
    Event::Control(Action::Cancel),
    Event::Control(Action::Steer),
    Event::Control(Action::Approve),
    Event::Control(Action::Deny),
    Event::Defer,
    Event::ReleaseDeferred,
    // A worker claims far more often than anything else happens.
    Event::Claim,
    Event::Claim,
    Event::Claim,
    Event::Claim,
    Event::Claim,
    Event::Checkpoint(TaskStatus::Queued),
    Event::Checkpoint(TaskStatus::Waiting),
    Event::Checkpoint(TaskStatus::Blocked),
    Event::Checkpoint(TaskStatus::Reporting),
    Event::Publish,
    Event::Retry,
    Event::Mutate,
    Event::Interrupt,
    Event::AskApproval,
    Event::ProposeApproval,
    Event::EscalateApproval,
    Event::WithdrawApproval,
    Event::StartApproval,
    Event::SettleApproval,
    Event::CancelConversation,
    Event::InterruptForeground,
    Event::PromoteForeground,
    Event::EndOrphans,
    Event::Prepare,
    Event::Reject,
    Event::Receive(operation::State::Running),
    Event::Receive(operation::State::Waiting),
    Event::Receive(operation::State::Completed),
    Event::Receive(operation::State::Failed),
    Event::Receive(operation::State::Unknown),
    Event::Collect,
    Event::LoseReceipt,
    Event::FailPoll,
    Event::Exceed,
    Event::FinishStop,
    Event::EndBlocked,
    Event::Recover,
    Event::Restart,
];

const STATES: [TaskStatus; 11] = [
    TaskStatus::Queued,
    TaskStatus::Running,
    TaskStatus::Waiting,
    TaskStatus::Pausing,
    TaskStatus::Paused,
    TaskStatus::Blocked,
    TaskStatus::Cancelling,
    TaskStatus::Cancelled,
    TaskStatus::Reporting,
    TaskStatus::Completed,
    TaskStatus::Failed,
];

/// The states a task may move to from STATE, whatever caused the move.
fn reachable(state: TaskStatus) -> &'static [TaskStatus] {
    use TaskStatus::*;

    match state {
        Queued => &[Running, Waiting, Paused, Blocked, Cancelling, Cancelled],
        Running => &[Queued, Waiting, Pausing, Blocked, Cancelling, Reporting],
        Waiting => &[Queued, Running, Pausing, Paused, Blocked, Cancelling, Cancelled],
        Pausing => &[Queued, Waiting, Paused, Blocked, Cancelling],
        Paused => &[Queued, Waiting, Pausing, Blocked, Cancelling, Cancelled],
        Blocked => &[Queued, Waiting, Pausing, Paused, Cancelling, Cancelled, Failed],
        Cancelling => &[Blocked, Cancelled],
        Reporting => &[Completed],
        Completed | Cancelled | Failed => &[],
    }
}

struct Random(u64);

impl Random {
    fn event(&mut self) -> Event {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;

        // The low bits of this generator repeat sooner than the high ones.
        EVENTS[((self.0 >> 32) % EVENTS.len() as u64) as usize]
    }
}

fn receipt(state: operation::State) -> operation::Receipt {
    operation::Receipt {
        state,
        handle: Some("opaque-handle".into()),
        result: (state == operation::State::Completed)
            .then(|| krabb_core::types::ToolResult::text("Done.")),
        detail: (state == operation::State::Waiting).then(|| "Which source?".into()),
    }
}

/// Applies EVENT to task ID; NAME is unique within the sequence.
fn apply(store: &mut state::Store, id: &str, event: Event, name: &str) -> std::io::Result<()> {
    let task = store.tasks[id].clone();

    let run = Run { id: id.into(), generation: task.step };
    let key = task.operation.as_ref().map(|operation| operation.start.id.clone());
    let key = key.unwrap_or_default();
    let approval = task.approval.as_ref().map(|approval| approval.id.clone()).unwrap_or_default();
    let now = unix_seconds();

    match event {
        Event::Control(action) => {
            let instruction = if action == Action::Steer { "Be brief." } else { "" };

            let command = Command {
                id: name.into(),
                action,
                revision: task.revision,
                instruction: instruction.into(),
            };

            store.control_task(id, &command).map(drop)
        }

        Event::Defer => {
            let command = defer::Command {
                id: name.into(),
                revision: task.revision,
                when: defer::When { at: now + 60, timezone: "UTC".into(), expression: None },
            };

            store.defer_task(id, &command, now).map(drop)
        }

        Event::ReleaseDeferred => store.release_deferred(now + 120).map(drop),
        Event::Claim => store.claim_task(id, u64::MAX - 1).map(drop),
        Event::Checkpoint(status) => store.checkpoint_task(id, "Saved.", status, 0, Some("Saved.")),
        Event::Publish => store.publish_task_notice(id),
        Event::Retry => store.retry_task_after(id, Failure::new(Kind::Transient), now),

        // What the worker saves before an action whose effect cannot be repeated.
        Event::Mutate => {
            if store.check_task_step(id, task.step).is_ok() {
                store.tasks.get_mut(id).unwrap().unsafe_step = true;
            }

            Ok(())
        }

        Event::Interrupt => store.uncertain_task_step(id, task.step),
        Event::AskApproval => store.request_approval(&run, 1, "shell", &json!({}), "Run it?"),
        Event::ProposeApproval => store.propose_approval(&run, 1, "shell", &json!({}), "Run it?"),
        Event::EscalateApproval => store.escalate_approval(&run),
        Event::WithdrawApproval => store.withdraw_approval(&run, 1),
        Event::StartApproval => store.start_approval(&run, &approval),

        Event::SettleApproval => {
            let message = Message {
                id: name.into(),
                session: id.into(),
                role: Role::System,
                sender: None,
                content: vec![Content::Text { text: "The action ran.".into() }],
            };

            store.settle_approval(&run, &approval, message)
        }

        Event::CancelConversation => store.cancel_tasks(&task.origin.session).map(drop),
        Event::InterruptForeground => store.interrupt_foreground(&task.origin.session),
        Event::PromoteForeground if !task.foreground => Ok(()),
        Event::PromoteForeground => store.promote_foreground(&run, "Continue in the background."),
        Event::EndOrphans => store.end_orphaned_schedule_runs(&[]).map(drop),

        Event::Prepare => {
            let spec = super::operations::spec(true);

            let start = Start { id: name.into(), name: "delegate".into(), arguments: json!({}) };

            store.prepare_operation(&run, "runner", spec, start)
        }

        Event::Reject => store.reject_operation(id, &key, (false, 0)),
        Event::Receive(state) => store.accept_operation(id, &key, receipt(state), None, now),
        Event::Collect => store.collect_operation(id, &key, now),
        Event::LoseReceipt => store.abandon_operation(id, &key),
        Event::FailPoll => store.fail_operation_poll(id, &key, now),
        Event::Exceed => store.exceed_operation(id, &key),
        Event::FinishStop => store.finish_stop(id, task.step),

        // Only the scheduler ends a run this way.
        Event::EndBlocked if task.schedule.is_none() => Ok(()),
        Event::EndBlocked => store.end_blocked_schedule_run(id).map(drop),
        Event::Recover => store.recover_task(id),
        Event::Restart => unreachable!("the sequence restarts the store itself"),
    }
}

/// The rules every task keeps after EVENT took it from BEFORE to AFTER.
fn check(event: Event, before: &state::Task, after: &state::Task, trace: &[Event]) {
    let (from, to) = (before.status, after.status);

    assert!(from == to || reachable(from).contains(&to), "{from:?} became {to:?}: {trace:?}");
    assert!(after.revision >= before.revision, "the revision went back: {trace:?}");
    assert!(after.step >= before.step, "the step went back: {trace:?}");

    let started = from != TaskStatus::Running && to == TaskStatus::Running;

    assert!(!started || matches!(event, Event::Claim | Event::Reject), "started: {trace:?}");

    // An action whose effect is unknown needs a person before any more work.
    if after.uncertain {
        assert!(!started && to != TaskStatus::Queued, "uncertain work goes on: {trace:?}");
    }

    if after.status.terminal() || to == TaskStatus::Reporting {
        assert!(after.approval.is_none(), "a finished task waits for approval: {trace:?}");
        assert!(after.deferred.is_none(), "a finished task would resume: {trace:?}");
    }

    if started && event == Event::Claim {
        assert!(!after.undecided(), "a new step could not ask again: {trace:?}");
    }

    if event == Event::Restart {
        assert!(to != TaskStatus::Running, "a restart left it running: {trace:?}");
        assert!(!to.stopping() || after.observing(), "a restart left it stopping: {trace:?}");
    }
}

#[test]
fn no_sequence_of_events_reaches_an_invalid_state() {
    let mut reached = Vec::new();

    for seed in 1..=SEQUENCES {
        let fixture = super::operations::fixture();
        let path = fixture.context.home.join("data/sessions/index.json");
        let id = fixture.id.as_str();
        let mut store = fixture.context.sessions.lock().unwrap();
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut trace = Vec::new();

        store.ensure_task(id, "model").unwrap();

        let kind = KINDS[seed as usize % KINDS.len()];
        let task = store.tasks.get_mut(id).unwrap();

        task.foreground = kind == Origin::Foreground;

        task.schedule = (kind == Origin::Schedule).then(|| state::ScheduleRun {
            scheduler: "scheduler".into(),
            item: json!({"id": 1, "run": 1, "attempt": 1}),
            finish: None,
            review: false,
        });

        store.save().unwrap();

        for index in 0..LENGTH {
            let event = random.event();
            let before = store.tasks[id].clone();

            trace.push(event);

            if event == Event::Restart {
                // Loading refuses a catalog that holds an invalid task.
                *store =
                    state::Store::load(&path).unwrap_or_else(|error| panic!("{error}: {trace:?}"));
            } else if apply(&mut store, id, event, &format!("e-{seed}-{index}")).is_err() {
                assert_eq!(
                    serde_json::to_value(&store.tasks[id]).unwrap(),
                    serde_json::to_value(&before).unwrap(),
                    "a refused event changed the task: {trace:?}"
                );
            }

            let after = &store.tasks[id];

            check(event, &before, after, &trace);

            if !reached.contains(&after.status) {
                reached.push(after.status);
            }
        }

        drop(store);

        let _ = fs::remove_dir_all(&fixture.context.home);
    }

    let missed = STATES.into_iter().filter(|state| !reached.contains(state)).collect::<Vec<_>>();

    assert!(missed.is_empty(), "no sequence reaches these states: {missed:?}");
}

#[test]
fn cancelling_a_conversation_ends_the_approval_its_task_waits_for() {
    for event in [Event::AskApproval, Event::ProposeApproval] {
        let fixture = super::operations::fixture();
        let path = fixture.context.home.join("data/sessions/index.json");
        let id = fixture.id.as_str();
        let mut store = fixture.context.sessions.lock().unwrap();

        store.ensure_task(id, "model").unwrap();
        apply(&mut store, id, Event::Claim, "claim").unwrap();
        apply(&mut store, id, event, "ask").unwrap();

        assert!(store.tasks[id].approval.is_some());

        apply(&mut store, id, Event::CancelConversation, "cancel").unwrap();

        // The next start must read what was saved, and finish the stop.
        *store = state::Store::load(&path).unwrap();

        assert_eq!(store.tasks[id].status, TaskStatus::Cancelled);
        assert!(store.tasks[id].approval.is_none());

        drop(store);

        let _ = fs::remove_dir_all(&fixture.context.home);
    }
}

#[test]
fn a_step_that_ends_before_the_decision_leaves_the_task_waiting_for_it() {
    let fixture = super::operations::fixture();
    let id = fixture.id.as_str();
    let mut store = fixture.context.sessions.lock().unwrap();

    store.ensure_task(id, "model").unwrap();
    apply(&mut store, id, Event::Claim, "claim").unwrap();
    apply(&mut store, id, Event::ProposeApproval, "ask").unwrap();
    apply(&mut store, id, Event::Retry, "timeout").unwrap();

    assert_eq!(store.tasks[id].status, TaskStatus::Blocked);
    assert!(store.tasks[id].notice.is_some());

    apply(&mut store, id, Event::Control(Action::Approve), "approve").unwrap();

    assert_eq!(store.tasks[id].approval.as_ref().unwrap().decision, Some(true));

    drop(store);

    let _ = fs::remove_dir_all(&fixture.context.home);
}

#[test]
fn a_result_is_delivered_although_an_approval_was_never_decided() {
    let fixture = super::operations::fixture();
    let id = fixture.id.as_str();
    let mut store = fixture.context.sessions.lock().unwrap();

    store.ensure_task(id, "model").unwrap();
    apply(&mut store, id, Event::Claim, "claim").unwrap();
    apply(&mut store, id, Event::ProposeApproval, "ask").unwrap();
    apply(&mut store, id, Event::Checkpoint(TaskStatus::Reporting), "report").unwrap();
    apply(&mut store, id, Event::Publish, "publish").unwrap();

    assert_eq!(store.tasks[id].status, TaskStatus::Completed);

    drop(store);

    let _ = fs::remove_dir_all(&fixture.context.home);
}

#[test]
fn a_start_finishes_a_cancelled_task_saved_with_its_approval() {
    let fixture = super::operations::fixture();
    let path = fixture.context.home.join("data/sessions/index.json");
    let id = fixture.id.as_str();
    let mut store = fixture.context.sessions.lock().unwrap();

    store.ensure_task(id, "model").unwrap();
    apply(&mut store, id, Event::Claim, "claim").unwrap();
    apply(&mut store, id, Event::ProposeApproval, "ask").unwrap();

    store.tasks.get_mut(id).unwrap().status = TaskStatus::Cancelling;
    store.save().unwrap();

    *store = state::Store::load(&path).unwrap();

    assert_eq!(store.tasks[id].status, TaskStatus::Cancelled);

    drop(store);

    let _ = fs::remove_dir_all(&fixture.context.home);
}

#[test]
fn uncertain_work_is_not_handed_to_the_background() {
    let fixture = super::operations::fixture();
    let id = fixture.id.as_str();
    let mut store = fixture.context.sessions.lock().unwrap();

    store.ensure_task(id, "model").unwrap();
    store.tasks.get_mut(id).unwrap().foreground = true;
    apply(&mut store, id, Event::Claim, "claim").unwrap();
    apply(&mut store, id, Event::Mutate, "mutate").unwrap();
    apply(&mut store, id, Event::Interrupt, "interrupt").unwrap();

    assert!(store.tasks[id].uncertain);
    assert!(apply(&mut store, id, Event::PromoteForeground, "promote").is_err());
    assert_eq!(store.tasks[id].status, TaskStatus::Running);

    drop(store);

    let _ = fs::remove_dir_all(&fixture.context.home);
}
