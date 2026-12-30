mod approval;
pub(crate) use approval::Approval;
mod budget;
pub(crate) use budget::TokensExhausted;
mod controls;
mod defer;
mod operation;
pub(crate) use operation::{Operation, Phase as OperationPhase};
mod foreground;
mod input;
pub(crate) use input::Input;
pub(super) mod retired;
mod retry;
mod transcript;
pub(crate) use retry::Retry;

use super::*;
use crate::origin::{Destination, Origin};
use std::cmp::Reverse;

pub(crate) const LIMIT: usize = 64;
pub(crate) const CHECKPOINT_LIMIT: usize = 32 * 1024;
const UPDATE_INTERVAL: u64 = 60;
/// Steps in a row that may end at a limit without anything new before the task stops.
pub(crate) const STALL_LIMIT: u32 = 2;
/// Steps in a row that may end at a limit without a checkpoint, whatever they found. It bounds
/// what a confused model spends, and keeps each of their calls in the note for the next step.
pub(crate) const UNSAVED_LIMIT: u32 = 5;
pub(crate) const CHECKPOINT_SAVED: &str = "Checkpoint saved; this step has ended.";
/// The answer to a checkpoint call that the host overtook with one of its own.
const CHECKPOINT_UNSAVED: &str = "This checkpoint was not saved; the host ended this step.";
const NOT_FOUND: &str = "Task not found.";
const ORPHANED: &str = "The run ended because its scheduler was uninstalled.";

pub(crate) use krabb_core::task::State as TaskStatus;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Notice {
    id: String,
    text: String,
    /// Whether the model wrote the text, so it posts as the assistant rather than the host.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    model: bool,
}

impl Notice {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

/// The scheduled run a task carries out, so its outcome goes back to the scheduler that
/// claimed it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ScheduleRun {
    pub scheduler: String,
    /// The scheduler's claim, with the schedule's ID, run, attempt and captured context.
    pub item: serde_json::Value,
    /// The scheduler's answer once it accepted the outcome.
    #[serde(default)]
    pub finish: Option<serde_json::Value>,
    /// Whether the run ended blocked, so its schedule pauses for review.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review: bool,
}

impl ScheduleRun {
    pub fn id(&self) -> u64 {
        self.item["id"].as_u64().unwrap_or_default()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Task {
    pub id: String,
    pub instruction: String,
    pub checkpoint: String,
    pub provider: String,
    pub model: String,
    pub workspace: PathBuf,
    pub origin: Origin,
    #[serde(default)]
    pub foreground: bool,
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub input: Option<Input>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub operation: Option<Operation>,
    #[serde(default)]
    pub approval: Option<Approval>,
    #[serde(default)]
    pub budget: Option<krabb_core::execution::budget::Budget>,
    #[serde(default)]
    pub grants: Vec<krabb_core::execution::budget::GrantReceipt>,
    #[serde(default)]
    pub deferred: Option<krabb_core::task::defer::Receipt>,
    #[serde(default)]
    pub deferrals: Vec<krabb_core::task::defer::Receipt>,
    pub tools: bool,
    pub shell: bool,
    pub status: TaskStatus,
    pub unsafe_step: bool,
    #[serde(default)]
    pub uncertain: bool,
    /// The last step that the model ended with a checkpoint. Records from before 0.2 lack it.
    #[serde(default)]
    pub checkpointed: Option<u64>,
    /// Steps in a row that ended at a limit and brought nothing new.
    #[serde(default)]
    pub stalls: u32,
    /// Steps in a row that ended at a limit without a checkpoint.
    #[serde(default)]
    pub unsaved: u32,
    #[serde(default)]
    pub commands: Vec<krabb_core::task::Receipt>,
    #[serde(default)]
    pub restart: bool,
    pub step: u64,
    pub revision: u64,
    pub failures: u32,
    #[serde(default)]
    pub retry: Option<Retry>,
    pub next: u64,
    pub created: u64,
    pub updated: u64,
    pub notice: Option<Notice>,
    pub last_notice: String,
    pub last_notified: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleRun>,
}

impl Task {
    /// A working copy of the task's execution account.
    pub(super) fn account(&self) -> std::io::Result<krabb_core::execution::budget::Budget> {
        self.budget.clone().ok_or_else(|| std::io::Error::other("Task accounting is missing."))
    }

    pub fn protected(&self) -> bool {
        !self.status.terminal()
            || self.notice.is_some()
            || self.uncertain
            || self.observing()
            || self.budget.as_ref().is_some_and(|budget| budget.pending.is_some())
            || self.reporting()
    }

    /// A reply that stopped for good and that nothing waits on, so only a person could resume it.
    fn abandoned(&self) -> bool {
        self.status == TaskStatus::Blocked
            && self.foreground
            && self.schedule.is_none()
            && self.operation.is_none()
            && self.approval.is_none()
            && self.deferred.is_none()
            && self.notice.is_none()
            && !self.uncertain
            && self.budget.as_ref().is_none_or(|budget| budget.pending.is_none())
    }

    /// A scheduled run whose outcome the scheduler has not accepted yet.
    pub fn reporting(&self) -> bool {
        self.schedule.as_ref().is_some_and(|run| run.finish.is_none())
    }

    pub fn destination(&self) -> Result<Destination, crate::PluginError> {
        self.origin.destination()
    }
}

impl Store {
    pub(crate) fn task(&self, id: &str) -> std::io::Result<&Task> {
        self.tasks.get(id).ok_or_else(|| std::io::Error::other(NOT_FOUND))
    }

    pub(crate) fn session(&self, id: &str) -> std::io::Result<&Session> {
        self.sessions.get(id).ok_or_else(|| std::io::Error::other("Conversation not found."))
    }

    pub(super) fn validate_tasks(&self) -> std::io::Result<()> {
        if self.tasks.len() > LIMIT {
            return Err(std::io::Error::other("Background task capacity exceeded."));
        }

        for (id, task) in &self.tasks {
            if let Some(approval) = &task.approval {
                approval.validate()?;

                if task.status.terminal() || approval.generation > task.step {
                    return Err(std::io::Error::other("Invalid pending approval."));
                }
            }

            if task.request.is_some() != task.input.is_some()
                || task.input.as_ref().is_some_and(|input| !input.valid())
                || task.request.as_ref().is_some_and(|request| request.is_empty())
            {
                return Err(std::io::Error::other("Task input identity is missing or invalid."));
            }

            task.budget
                .as_ref()
                .ok_or_else(|| std::io::Error::other("Task execution accounting is missing."))?
                .validate()
                .map_err(std::io::Error::other)?;

            if task.deferrals.len() > 32
                || task.deferrals.iter().any(|receipt| {
                    receipt.command.validate().is_err()
                        || task
                            .commands
                            .iter()
                            .any(|control| control.command.id == receipt.command.id)
                        || !matches!(receipt.state, TaskStatus::Paused | TaskStatus::Pausing)
                        || defer::validate(&receipt.command.when).is_err()
                        || receipt.command.revision >= receipt.revision
                        || receipt.revision > task.revision
                })
                || task
                    .deferrals
                    .iter()
                    .map(|receipt| &receipt.command.id)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    != task.deferrals.len()
                || task.deferred.as_ref().is_some_and(|receipt| {
                    !task.deferrals.contains(receipt)
                        || task.uncertain
                        || !matches!(task.status, TaskStatus::Paused | TaskStatus::Pausing)
                        || krabb_date::validate_timezone(&receipt.command.when.timezone).is_err()
                })
            {
                return Err(std::io::Error::other("Invalid deferred task control."));
            }

            if let Some(operation) = &task.operation {
                operation.validate()?;
            }

            if let Some(retry) = &task.retry {
                retry.failure.validate().map_err(std::io::Error::other)?;

                if !retry.failure.kind.retryable()
                    && retry.failure.kind != krabb_core::failure::Kind::Unknown
                {
                    return Err(std::io::Error::other("Invalid saved retry outcome."));
                }
            }

            if task.failures > 0 && task.retry.is_none() {
                return Err(std::io::Error::other(
                    "The saved retry reason and deadline are missing.",
                ));
            }

            if id != &task.id
                || !is_task_session(id)
                || !valid(id)
                || !valid(&task.provider)
                || !valid(&task.origin.session)
                || task.instruction.is_empty()
                || task.instruction.len() > crate::TOOL_ARGS_LIMIT
                || task.revision == u64::MAX
                || task.step == u64::MAX
                || task.grants.len() > 32
                || task.grants.iter().any(|receipt| {
                    receipt.grant.validate().is_err()
                        || receipt.grant.revision >= receipt.revision
                        || receipt.revision > task.revision
                })
                || task
                    .grants
                    .iter()
                    .map(|receipt| &receipt.grant.id)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    != task.grants.len()
                || task.commands.len() > 32
                || task.commands.iter().any(|receipt| {
                    receipt.command.validate().is_err()
                        || receipt.command.revision >= receipt.revision
                        || receipt.revision > task.revision
                })
                || task
                    .commands
                    .iter()
                    .map(|receipt| &receipt.command.id)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    != task.commands.len()
                || task.checkpoint.len() > CHECKPOINT_LIMIT
                || task.model.is_empty()
                || task.model.len() > crate::META_LIMIT
                || !task.workspace.is_absolute()
                || task.request.as_ref().is_some_and(|id| id.len() > crate::META_LIMIT)
                || task.result.as_ref().is_some_and(|text| text.len() > crate::TEXT_LIMIT)
                || task.last_notice.len() > crate::TEXT_LIMIT
                || task.notice.as_ref().is_some_and(|notice| {
                    !valid(&notice.id) || notice.text.len() > crate::TEXT_LIMIT
                })
                || task.origin.source.is_none()
                || task.destination().is_err()
            {
                return Err(std::io::Error::other("Invalid background task record."));
            }
        }

        Ok(())
    }

    pub(super) fn recover_tasks(&mut self) -> std::io::Result<bool> {
        let mut changed = self.restore_inputs()?;

        for task in self.tasks.values_mut() {
            // Versions up to 0.1.3 could save a task being cancelled, or reporting its result, with
            // an approval. It could then never end, or kept Krabb from starting.
            if matches!(task.status, TaskStatus::Cancelling | TaskStatus::Reporting) {
                changed |= task.approval.take().is_some();
            }

            if let Some(budget) = &mut task.budget {
                changed |= budget.recover().map_err(std::io::Error::other)?;
            }

            if let Some(operation) = &mut task.operation {
                if operation.phase == OperationPhase::Dispatching {
                    // Only a start nobody paused or stopped may be sent again later.
                    let untouched = matches!(
                        task.status,
                        TaskStatus::Queued
                            | TaskStatus::Running
                            | TaskStatus::Waiting
                            | TaskStatus::Blocked
                    );

                    operation.phase = OperationPhase::Uncertain;
                    operation.recovered = untouched.then_some(false);
                    task.uncertain = true;
                    task.deferred = None;
                    task.unsafe_step = false;

                    if !task.status.terminal() {
                        task.status = TaskStatus::Blocked;
                    }

                    task.revision = task.revision.saturating_add(1);
                    task.notice = Some(Notice {
                        id: format!("{}-event-{}", task.id, task.revision),
                        text: "The operation's start receipt was lost. Review its effects \
                               before another start."
                            .into(),
                        model: false,
                    });

                    changed = true;
                    continue;
                }

                if operation.active() {
                    if task.status == TaskStatus::Running {
                        task.status = TaskStatus::Waiting;
                    }

                    task.unsafe_step = false;
                    task.next = task.next.min(now().saturating_add(300));
                    changed = true;
                    continue;
                }
            }

            if task.status == TaskStatus::Paused
                && task.commands.is_empty()
                && task.deferred.is_none()
            {
                task.status = TaskStatus::Blocked;
                changed = true;
            }

            if task.status != TaskStatus::Running && !task.status.stopping() {
                continue;
            }

            let stopping = task.status.stopping();
            task.uncertain |= task.unsafe_step;
            task.status = if task.status == TaskStatus::Cancelling {
                TaskStatus::Cancelled
            } else if task.uncertain {
                TaskStatus::Blocked
            } else if !stopping
                && task.approval.as_ref().is_some_and(|approval| approval.decision.is_none())
            {
                Store::approval_notice(task);
                TaskStatus::Blocked
            } else if stopping && !task.restart {
                TaskStatus::Paused
            } else {
                task.drop_undecided();
                task.next = now();
                TaskStatus::Queued
            };

            if task.uncertain || task.status.terminal() {
                task.deferred = None;
            }

            task.restart = false;
            task.revision = task.revision.saturating_add(1);

            if task.uncertain {
                task.notice = Some(Notice {
                    id: format!("{}-event-{}", task.id, task.revision),
                    text:
                        "A task was interrupted during an action. Its effects need review before \
                        related work resumes."
                            .into(),
                    model: false,
                });
            }

            changed = true;
        }

        changed |= self.fence_inputs();
        Ok(changed)
    }

    pub fn enqueue_task(&mut self, task: Task) -> std::io::Result<()> {
        // A scheduled run starts from no turn, so there is no reply to hand off from.
        let handoff = task.schedule.is_none();

        self.insert_task(task, handoff)
    }

    /// The task to retire before another one is saved, or none while there is room.
    ///
    /// Finished tasks go first. Without one, a provider outage could fill every place with
    /// blocked replies and leave no conversation able to start another, so the oldest abandoned
    /// reply goes, from the conversation that holds the most of them.
    pub(crate) fn retiring(&self) -> std::io::Result<Option<String>> {
        if self.tasks.len() < LIMIT {
            return Ok(None);
        }

        let finished =
            self.tasks.values().filter(|task| !task.protected()).min_by_key(|task| task.updated);

        if let Some(task) = finished {
            return Ok(Some(task.id.clone()));
        }

        let mut abandoned = BTreeMap::<&str, Vec<&Task>>::new();

        for task in self.tasks.values().filter(|task| task.abandoned()) {
            abandoned.entry(&task.origin.session).or_default().push(task);
        }

        abandoned
            .values()
            .filter_map(|tasks| {
                let oldest = tasks.iter().min_by_key(|task| task.updated)?;

                Some((tasks.len(), oldest))
            })
            .max_by_key(|(held, oldest)| (*held, Reverse(oldest.updated)))
            .map(|(_, oldest)| Some(oldest.id.clone()))
            .ok_or_else(|| std::io::Error::other("Task capacity is full."))
    }

    pub(super) fn insert_task(&mut self, task: Task, handoff: bool) -> std::io::Result<()> {
        if self.tasks.contains_key(&task.id) {
            return Err(std::io::Error::other("The background task already exists."));
        }

        let retire = self.retiring()?;

        self.change(|store| {
            if let Some(id) = retire {
                store.retire_task(&id);
            }

            if handoff {
                host_receipt(
                    store,
                    &task.origin.session,
                    crate::routing::NAME,
                    &format!("{}-handoff", task.id),
                    "The background goal is saved. Its result will be delivered automatically.",
                );
            }

            store.tasks.insert(task.id.clone(), task);
        })
    }

    pub fn claim_task(&mut self, id: &str, at: u64) -> std::io::Result<Task> {
        let task = self.task(id)?;

        if !task.monitored() && (self.conflicting_input(task) || self.missing_input(task)) {
            let error = if self.conflicting_input(task) {
                krabb_core::task::ControlError::Identity
            } else {
                krabb_core::task::ControlError::Input
            };

            self.change(|store| {
                store.fence_inputs();
            })?;
            return Err(std::io::Error::other(error));
        }

        if !(matches!(task.status, TaskStatus::Queued | TaskStatus::Waiting)
            || task.monitored()
                && (task.status.stopping()
                    || matches!(
                        task.status,
                        TaskStatus::Paused | TaskStatus::Cancelled | TaskStatus::Blocked
                    )))
            || task.ready_at() > at
            || task.notice.is_some() && !task.monitored()
        {
            return Err(std::io::Error::other("The background task is not ready."));
        }

        if task.foreground
            && !task.monitored()
            && self
                .sessions
                .get(&task.origin.session)
                .is_some_and(|session| session.status == "working" || session.inflight.is_some())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "The originating conversation is still active.",
            ));
        }

        if task.foreground
            && !task.monitored()
            && self.tasks.values().any(|other| {
                other.id != task.id
                    && other.foreground
                    && !other.monitored()
                    && other.origin.session == task.origin.session
                    && (other.status == TaskStatus::Running || other.status.stopping())
            })
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "The previous foreground request is still active.",
            ));
        }

        let mut budget = task.account()?;
        budget.recover().map_err(std::io::Error::other)?;

        self.change(|store| {
            let task = store.tasks.get_mut(id).unwrap();

            // A recovering task stays blocked while its start is sent again, so a person's
            // control still acts on a task waiting for review.
            if !task.monitored() {
                task.status = TaskStatus::Running;

                // Nobody waits for the last step's answer any more, and it would refuse this one's.
                task.drop_undecided();
                task.revision = task.revision.saturating_add(1);
            }

            task.unsafe_step = false;
            task.budget = Some(budget);
            task.step = task.step.saturating_add(1);
            task.updated = at;

            if let Some(session) = store.sessions.get_mut(id) {
                session.inflight = None;
                session.queued.clear();
                session.queue_roles.clear();
                session.status = "idle".into();
            }
        })?;

        Ok(self.tasks[id].clone())
    }

    pub fn recover_task(&mut self, id: &str) -> std::io::Result<()> {
        self.recover_budget(id)?;
        let task = self.task(id)?;

        if let Some(operation) = &task.operation {
            if operation.phase == OperationPhase::Dispatching {
                let key = operation.start.id.clone();
                return self.abandon_operation(id, &key);
            }

            if operation.active() {
                if task.status == TaskStatus::Running {
                    return self.change(|store| {
                        store.tasks.get_mut(id).unwrap().status = TaskStatus::Waiting;
                    });
                }

                return Ok(());
            }
        }

        if task.status.stopping() {
            return self.finish_stop(id, task.step);
        }

        if task.status != TaskStatus::Running {
            return Ok(());
        }

        if task.unsafe_step {
            let checkpoint = task.checkpoint.clone();
            self.uncertain_task(id)?;
            return self.checkpoint_task(
                id,
                &checkpoint,
                TaskStatus::Blocked,
                now(),
                Some(
                    "The background task was interrupted during an action and is paused to avoid \
                    repeating its effects.",
                ),
            );
        }

        if task.approval.as_ref().is_some_and(|approval| approval.decision.is_none()) {
            return self.change(|store| {
                let task = store.tasks.get_mut(id).unwrap();
                task.status = TaskStatus::Blocked;
                task.revision = task.revision.saturating_add(1);
                task.updated = now();
                Store::approval_notice(task);
            });
        }

        self.change(|store| {
            let task = store.tasks.get_mut(id).unwrap();
            task.status = TaskStatus::Queued;
            task.revision = task.revision.saturating_add(1);
            task.next = now();
        })
    }

    pub fn checkpoint_task(
        &mut self,
        id: &str,
        checkpoint: &str,
        status: TaskStatus,
        next: u64,
        message: Option<&str>,
    ) -> std::io::Result<()> {
        self.checkpoint_task_by(id, checkpoint, status, next, message, false)
    }

    /// Saves a checkpoint whose message the model wrote, such as its progress or blocker.
    pub fn checkpoint_task_from_model(
        &mut self,
        id: &str,
        checkpoint: &str,
        status: TaskStatus,
        next: u64,
        message: Option<&str>,
    ) -> std::io::Result<()> {
        self.checkpoint_task_by(id, checkpoint, status, next, message, true)
    }

    fn checkpoint_task_by(
        &mut self,
        id: &str,
        checkpoint: &str,
        status: TaskStatus,
        next: u64,
        message: Option<&str>,
        model: bool,
    ) -> std::io::Result<()> {
        if checkpoint.len() > CHECKPOINT_LIMIT
            || message.is_some_and(|text| text.is_empty() || text.len() > crate::TEXT_LIMIT)
        {
            return Err(std::io::Error::other("Background checkpoint exceeds its limits."));
        }

        let task = self.task(id)?;

        if task.status != TaskStatus::Running {
            return Err(std::io::Error::other("The background task is not running."));
        }

        if task.uncertain && status != TaskStatus::Blocked {
            return Err(std::io::Error::other(
                "A tool outcome is uncertain; this task must pause.",
            ));
        }

        self.change(|store| {
            let task = store.tasks.get_mut(id).unwrap();

            if status == TaskStatus::Reporting {
                task.result = message.map(str::to_owned);
                task.approval = None;
            }

            // A person can still decide what a blocked task waits for; any other step asks again.
            if status != TaskStatus::Blocked {
                task.drop_undecided();
            }

            task.checkpoint = checkpoint.into();
            task.status = status;
            task.next = next;
            task.unsafe_step = false;
            task.failures = 0;
            task.retry = None;
            task.updated = now();
            task.revision = task.revision.saturating_add(1);

            if model {
                task.checkpointed = Some(task.step);
                task.stalls = 0;
                task.unsaved = 0;
            }

            if let Some(message) = message
                && (matches!(status, TaskStatus::Blocked | TaskStatus::Reporting)
                    || (message != task.last_notice
                        && now().saturating_sub(task.last_notified) >= UPDATE_INTERVAL))
            {
                task.notice = Some(Notice {
                    id: format!("{id}-event-{}", task.revision),
                    text: message.into(),
                    model: model || status == TaskStatus::Reporting,
                });
            }

            if let Some(session) = store.sessions.get_mut(id) {
                session.phase = "safe".into();
            }

            let receipt = format!("{id}-checkpoint-{}", store.tasks[id].revision);
            let text = if model { CHECKPOINT_SAVED } else { CHECKPOINT_UNSAVED };

            host_receipt(store, id, crate::tasks::CHECKPOINT, &receipt, text);
        })
    }

    /// Lets a step end safely once every action in it has its saved answer: the next step reads
    /// those answers, so it cannot repeat one without knowing.
    pub fn settle_step(&mut self, run: &krabb_core::task::Run) -> std::io::Result<()> {
        self.check_task_step(&run.id, run.generation)?;

        let task = self.task(&run.id)?;

        if task.uncertain || !task.unsafe_step {
            return Ok(());
        }

        self.change(|store| {
            store.tasks.get_mut(&run.id).unwrap().unsafe_step = false;

            if let Some(session) = store.sessions.get_mut(&run.id) {
                session.phase = "safe".into();
            }
        })
    }

    /// Goes on in a new step after one that ended at a limit without a checkpoint. A task whose
    /// steps bring nothing new, or never save where they stand, stops with REASON instead.
    pub fn continue_task(
        &mut self,
        id: &str,
        progressed: bool,
        reason: &str,
    ) -> std::io::Result<()> {
        let task = self.task(id)?;

        if task.status != TaskStatus::Running || task.unsafe_step || task.uncertain {
            return Err(std::io::Error::other("The task cannot go on without a review."));
        }

        let stalls = if progressed { 0 } else { task.stalls.saturating_add(1) };

        let unsaved = task.unsaved.saturating_add(1);
        let undecided = task.undecided();

        self.change(|store| {
            let task = store.tasks.get_mut(id).unwrap();

            task.stalls = stalls;
            task.unsaved = unsaved;
            task.failures = 0;
            task.retry = None;
            task.updated = now();
            task.next = now().saturating_add(1);
            task.revision = task.revision.saturating_add(1);

            if undecided {
                task.status = TaskStatus::Blocked;
                Store::approval_notice(task);
            } else if stalls >= STALL_LIMIT || unsaved >= UNSAVED_LIMIT {
                task.status = TaskStatus::Blocked;
                task.notice = Some(Notice {
                    id: format!("{id}-event-{}", task.revision),
                    text: reason.into(),
                    model: false,
                });
            } else {
                task.status = TaskStatus::Queued;
            }
        })
    }

    pub fn uncertain_task(&mut self, id: &str) -> std::io::Result<()> {
        if !self.tasks.get(id).is_some_and(|task| task.unsafe_step) {
            return Ok(());
        }

        self.change(|store| {
            let task = store.tasks.get_mut(id).unwrap();
            task.uncertain = true;
            task.deferred = None;
        })
    }

    #[cfg(all(test, unix))]
    pub fn resume_task(&mut self, id: &str, instruction: &str) -> std::io::Result<()> {
        self.control_task(
            id,
            &krabb_core::task::Command {
                id: format!("resume-{}", crate::schedule_id().map_err(std::io::Error::other)?),
                action: krabb_core::task::Action::Resume,
                revision: self.task(id)?.revision,
                instruction: instruction.into(),
            },
        )?;
        Ok(())
    }

    pub fn cancel_tasks(&mut self, session: &str) -> std::io::Result<Vec<String>> {
        let ids: Vec<_> = self
            .tasks
            .values()
            .filter(|task| {
                // A scheduled run belongs to its schedule, not to the chat it reports to.
                let reached = task.id == session
                    || (task.origin.session == session && task.schedule.is_none());

                reached && !task.status.terminal() && task.status != TaskStatus::Reporting
            })
            .map(|task| task.id.clone())
            .collect();

        if ids.is_empty() {
            return Ok(ids);
        }

        self.change(|store| {
            for id in &ids {
                let task = store.tasks.get_mut(id).unwrap();
                task.status = if task.observing() {
                    TaskStatus::Cancelling
                } else {
                    task.status.request(krabb_core::task::Action::Cancel).unwrap_or(task.status)
                };

                task.restart = false;
                task.deferred = None;
                task.approval = None;
                task.revision = task.revision.saturating_add(1);
                task.notice = None;
                task.updated = now();

                if let Some(session) = store.sessions.get_mut(id) {
                    session.status = "cancelled".into();
                }
            }
        })?;

        Ok(ids)
    }

    /// Ends the blocked scheduled run ID before its outcome goes back, so nobody resumes it
    /// once the schedule has moved on; false when it is no longer blocked.
    pub fn end_blocked_schedule_run(&mut self, id: &str) -> std::io::Result<bool> {
        if self.task(id)?.status != TaskStatus::Blocked {
            return Ok(false);
        }

        self.change_tasks(|tasks| {
            let task = tasks.get_mut(id).unwrap();

            task.status = TaskStatus::Failed;
            task.approval = None;
            task.revision = task.revision.saturating_add(1);
            task.updated = now();

            if let Some(run) = &mut task.schedule {
                run.review = true;
            }
        })?;

        Ok(true)
    }

    /// Saves the scheduler's answer for the scheduled run ID.
    pub fn finish_schedule_run(
        &mut self,
        id: &str,
        finish: serde_json::Value,
    ) -> std::io::Result<()> {
        self.task(id)?;

        self.change_tasks(|tasks| {
            let task = tasks.get_mut(id).unwrap();

            if let Some(run) = &mut task.schedule {
                run.finish = Some(finish);
            }
        })
    }

    /// Ends every scheduled run whose scheduler is not in INSTALLED, since nobody is left to
    /// accept its outcome: it is cancelled like any task, and its outcome is recorded with the
    /// reason, so it stops keeping its conversation from being deleted once it has stopped. A
    /// running step or an observed operation stops through cancelling, never cut off
    /// mid-effect. Returns the ended runs.
    pub fn end_orphaned_schedule_runs(
        &mut self,
        installed: &[String],
    ) -> std::io::Result<Vec<String>> {
        let ids = self
            .tasks
            .values()
            .filter(|task| task.reporting())
            .filter(|task| {
                task.schedule.as_ref().is_some_and(|run| !installed.contains(&run.scheduler))
            })
            .map(|task| task.id.clone())
            .collect::<Vec<_>>();

        if ids.is_empty() {
            return Ok(ids);
        }

        self.change_tasks(|tasks| {
            for id in &ids {
                let task = tasks.get_mut(id).unwrap();

                // A run already reporting has its result, so it completes; the cancel below
                // would leave it reporting for good, keeping its conversation.
                if task.status == TaskStatus::Reporting {
                    task.status = TaskStatus::Completed;
                }

                if !task.status.terminal() {
                    task.status = if task.observing() {
                        TaskStatus::Cancelling
                    } else {
                        task.status.request(krabb_core::task::Action::Cancel).unwrap_or(task.status)
                    };

                    task.restart = false;
                    task.deferred = None;
                    task.approval = None;
                    task.notice = None;
                }

                let (status, success) = match task.status {
                    TaskStatus::Completed => ("completed", true),
                    TaskStatus::Failed => ("failed", false),
                    _ => ("cancelled", false),
                };

                let result = task.result.get_or_insert_with(|| ORPHANED.into()).clone();

                task.revision = task.revision.saturating_add(1);
                task.updated = now();

                if let Some(run) = &mut task.schedule {
                    run.finish = Some(serde_json::json!({
                        "finished": true,
                        "status": status,
                        "success": success,
                        "cancelled": status == "cancelled",
                        "result": result,
                    }));
                }
            }
        })?;

        Ok(ids)
    }

    /// Delivers a short update from a running step through the task's notice path. An update
    /// is dropped, not queued, while another notice is pending or when it cannot be published,
    /// so a stale one never goes out late.
    pub fn post_task_update(&mut self, id: &str, text: &str, model: bool) -> std::io::Result<()> {
        let task = self.task(id)?;

        // A scheduled run reports once, through its schedule's destinations.
        if task.notice.is_some() || task.status != TaskStatus::Running || task.schedule.is_some() {
            return Ok(());
        }

        let stamp =
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |value| value.as_nanos());
        let notice = Notice { id: format!("{id}{UPDATE}{stamp}"), text: text.into(), model };
        let update = notice.id.clone();

        self.change(|store| {
            if let Some(task) = store.tasks.get_mut(id) {
                task.notice = Some(notice);
            }
        })?;

        let published = self.publish_task_notice(id);

        if published.is_err() {
            self.change(|store| {
                if let Some(task) = store.tasks.get_mut(id)
                    && task.notice.as_ref().is_some_and(|notice| notice.id == update)
                {
                    task.notice = None;
                }
            })?;
        }

        published
    }

    pub fn publish_task_notice(&mut self, id: &str) -> std::io::Result<()> {
        let task = self.task(id)?;
        let Some(notice) = task.notice.clone() else { return Ok(()) };

        // A scheduled run reports once, through its schedule's destinations, and keeps the
        // notice only as the reason it hands back.
        if task.schedule.is_some() {
            return self.change_tasks(|tasks| {
                let task = tasks.get_mut(id).unwrap();

                task.last_notice = crate::clip(notice.text, 2_000);
                task.notice = None;

                if task.status == TaskStatus::Reporting {
                    task.status = TaskStatus::Completed;
                    task.revision = task.revision.saturating_add(1);
                }
            });
        }

        let destination = task.destination().map_err(std::io::Error::other)?;
        let origin = task.origin.session.clone();

        if !self.sessions.contains_key(&origin) {
            return Err(std::io::Error::other(
                "The background task's conversation no longer exists.",
            ));
        }

        if matches!(destination, Destination::Channel(_)) {
            self.make_room(1)?;
        }

        if matches!(destination, Destination::Channel(_)) && self.outbox.len() >= super::LIMIT {
            return Err(std::io::Error::other("The delivery outbox is full."));
        }

        self.change(|store| {
            {
                let session = store.sessions.get_mut(&origin).unwrap();
                session.messages.push(Message {
                    id: format!("task-notice-at-{}-{}", now().saturating_mul(1_000), notice.id),
                    session: origin.clone(),
                    role: Role::Assistant,
                    sender: Some(
                        if notice.model { "task" } else { krabb_core::types::SYSTEM }.into(),
                    ),
                    content: vec![krabb_core::types::Content::Text { text: notice.text.clone() }],
                });

                compact_messages(&mut session.messages, store.limits.messages);
                session.updated = now();
            }

            if let Destination::Channel(destination) = destination {
                store.outbox.push(Delivery {
                    id: notice.id.clone(),
                    channel: destination.channel,
                    chat: destination.chat,
                    private: destination.private,
                    thread: destination.thread,
                    text: notice.text.clone(),
                    attempts: 0,
                    created: now(),
                    status: DeliveryStatus::Pending,
                    last_error: None,
                    message_id: None,
                    updated: now(),
                });
            }

            let task = store.tasks.get_mut(id).unwrap();

            // Step updates keep the checkpoint pacing untouched, so a real checkpoint message
            // that follows an update still goes out.
            if !notice.id.contains(UPDATE) {
                task.last_notice = crate::clip(notice.text, 2_000);
                task.last_notified = now();
            }

            task.notice = None;

            if task.status == TaskStatus::Reporting {
                task.status = TaskStatus::Completed;
                task.revision = task.revision.saturating_add(1);
            }
        })
    }
}

/// Marks the notice IDs of step updates.
const UPDATE: &str = "-update-";

fn host_receipt(store: &mut Store, session: &str, tool: &str, id: &str, text: &str) {
    use krabb_core::types::Content;

    let Some(session) = store.sessions.get_mut(session) else { return };

    let Some(assistant) =
        session.messages.iter().rposition(|message| message.role == Role::Assistant)
    else {
        return;
    };

    if session
        .messages
        .iter()
        .rposition(|message| message.role == Role::User)
        .is_some_and(|user| user > assistant)
        || session.messages[assistant + 1..]
            .iter()
            .any(|message| message.role == Role::Tool && message.sender.as_deref() == Some(tool))
    {
        return;
    }

    let Some(position) = session.messages[assistant]
        .content
        .iter()
        .position(|content| matches!(content, Content::ToolCall { name, .. } if name == tool))
    else {
        return;
    };

    let mut offset = 0;
    let mut removed = Vec::new();

    session.messages[assistant].content.retain(|content| {
        let keep = offset <= position || !matches!(content, Content::ToolCall { .. });

        if let (false, Content::ToolCall { name, .. }) = (keep, content) {
            removed.push(name.clone());
        }

        offset += 1;
        keep
    });

    for name in removed {
        if let Some(result) = session.messages[assistant + 1..].iter().position(|message| {
            message.role == Role::Tool && message.sender.as_deref() == Some(name.as_str())
        }) {
            session.messages.remove(assistant + 1 + result);
        }
    }

    session.messages.push(Message {
        id: id.into(),
        session: session.id.clone(),
        role: Role::Tool,
        sender: Some(tool.into()),
        content: vec![Content::Text { text: text.into() }],
    });

    compact_messages(&mut session.messages, store.limits.messages);
}

#[cfg(test)]
mod tests {
    use super::*;
    use krabb_core::types::Content;

    fn call(name: &str) -> Content {
        Content::ToolCall {
            name: name.into(),
            args: serde_json::json!({}),
            id: None,
            thought_signature: None,
        }
    }

    #[test]
    fn a_host_receipt_drops_the_results_of_the_calls_it_removes() {
        let mut store = Store::default();

        store.create("task", "model").unwrap();

        let message = |id: &str, role: Role, sender: Option<&str>, content| Message {
            id: id.into(),
            session: "task".into(),
            role,
            sender: sender.map(str::to_owned),
            content,
        };

        store.sessions.get_mut("task").unwrap().messages = vec![
            message("assistant", Role::Assistant, None, vec![call("task"), call("read")]),
            message("read-result", Role::Tool, Some("read"), vec![]),
        ];

        host_receipt(&mut store, "task", "task", "receipt", "Saved.");

        let messages = &store.sessions["task"].messages;

        assert_eq!(
            messages.iter().map(|message| message.id.as_str()).collect::<Vec<_>>(),
            ["assistant", "receipt"]
        );

        assert_eq!(messages[0].content, vec![call("task")]);
    }
}
