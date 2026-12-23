use super::*;
use crate::state::TASK_LIMIT as LIMIT;

/// A store whose every task is a blocked reply, FLOOD of them in one chat and the rest in others.
fn full(flood: usize) -> Fixture {
    let fixture = Fixture::new(Principal::Client("desktop".into()));

    {
        let mut store = fixture.context.sessions.lock().unwrap();
        let mut sample = store.tasks[&fixture.id].clone();

        store.retire_task(&fixture.id);

        sample.foreground = true;
        sample.status = TaskStatus::Blocked;
        sample.notice = None;

        for index in 0..LIMIT {
            let mut task = sample.clone();

            task.id = format!("task-{index}");
            task.updated = 1_000 + index as u64;

            if index < flood {
                task.origin.session = "flood".into();
            }

            store.tasks.insert(task.id.clone(), task);
        }
    }

    fixture
}

#[test]
fn blocked_replies_never_keep_everybody_from_starting_a_task() {
    let fixture = full(40);

    let store = fixture.context.sessions.lock().unwrap();

    assert_eq!(store.retiring().unwrap().as_deref(), Some("task-0"));
}

#[test]
fn the_conversation_with_the_most_blocked_replies_makes_room_first() {
    let fixture = full(40);
    let mut store = fixture.context.sessions.lock().unwrap();

    store.tasks.get_mut("task-50").unwrap().updated = 1;

    assert_eq!(store.retiring().unwrap().as_deref(), Some("task-0"));
}

#[test]
fn the_oldest_blocked_reply_goes_when_conversations_hold_equally_many() {
    let fixture = full(0);
    let mut store = fixture.context.sessions.lock().unwrap();

    for (index, task) in store.tasks.values_mut().enumerate() {
        task.origin.session = format!("chat-{index:02}");
    }

    store.tasks.get_mut("task-30").unwrap().updated = 1;

    assert_eq!(store.retiring().unwrap().as_deref(), Some("task-30"));
}

#[test]
fn a_finished_task_makes_room_before_any_blocked_reply() {
    let fixture = full(40);
    let mut store = fixture.context.sessions.lock().unwrap();

    store.tasks.get_mut("task-60").unwrap().status = TaskStatus::Completed;

    assert_eq!(store.retiring().unwrap().as_deref(), Some("task-60"));
}

#[test]
fn blocked_work_that_something_waits_on_keeps_its_place() {
    let keep: [fn(&mut state::Task); 4] = [
        |task| task.uncertain = true,
        |task| task.foreground = false,
        |task| task.status = TaskStatus::Paused,
        |task| task.status = TaskStatus::Running,
    ];

    for change in keep {
        let fixture = full(40);
        let mut store = fixture.context.sessions.lock().unwrap();

        store.tasks.values_mut().for_each(change);

        assert_eq!(store.retiring().unwrap_err().to_string(), "Task capacity is full.");
    }
}

#[test]
fn a_blocked_reply_that_made_room_leaves_a_receipt_that_loads_again() {
    let fixture = full(40);
    let mut store = fixture.context.sessions.lock().unwrap();

    store.tasks.get_mut("task-0").unwrap().request = Some("request-0".into());
    store.retire_task("task-0");

    assert_eq!(store.retired.last().unwrap().state, TaskStatus::Cancelled);

    store.validate_retired().unwrap();
}
