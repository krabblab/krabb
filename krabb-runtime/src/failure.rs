use super::*;
use krabb_core::failure::{Failure, Kind};

/// Finds the typed core error, including one a store wrapped in an I/O error.
fn core<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a krabb_core::Error> {
    error.downcast_ref::<krabb_core::Error>().or_else(|| {
        error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
            .and_then(|inner| inner.downcast_ref::<krabb_core::Error>())
    })
}

pub(crate) fn classify(error: &(dyn std::error::Error + 'static)) -> Failure {
    if let Some(error) = core(error) {
        return match error {
            krabb_core::Error::Failed { failure, .. } if failure.validate().is_ok() => {
                failure.clone()
            }

            krabb_core::Error::Denied(_) => Failure::new(Kind::Denied),
            krabb_core::Error::Limit(_) => Failure::new(Kind::Exhausted),

            krabb_core::Error::Protocol(_) | krabb_core::Error::Json(_) => {
                Failure::new(Kind::Invalid)
            }

            krabb_core::Error::Io(error) => classify(error),
            _ => Failure::new(Kind::Unknown),
        };
    }

    if error.is::<inference::Refused>() || error.is::<accounting::Blocked>() {
        return Failure::new(Kind::Exhausted);
    }

    if let Some(error) = error.downcast_ref::<std::io::Error>() {
        return Failure::new(match error.kind() {
            std::io::ErrorKind::TimedOut => Kind::TimedOut,
            std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::UnexpectedEof => Kind::Transient,
            std::io::ErrorKind::PermissionDenied => Kind::Denied,
            std::io::ErrorKind::NotFound => Kind::Missing,
            std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData => Kind::Invalid,
            _ => Kind::Unknown,
        });
    }

    Failure::new(Kind::Unknown)
}

/// The model asked for a tool this turn does not have. It has a type so the blocked task can name
/// the tool, and stays unclassified otherwise, so the turn recovers like any error of Krabb's own.
#[derive(Debug)]
pub(crate) struct MissingTool(pub String);

impl std::fmt::Display for MissingTool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = approval::facts::clipped(&self.0, TOOL_NAME_LIMIT).replace('`', "'");

        write!(formatter, "The model requested unavailable tool `{name}`.")
    }
}

impl std::error::Error for MissingTool {}

/// The model chooses the name, so a notice shows only this many characters of it.
const TOOL_NAME_LIMIT: usize = 64;

const WAIT_LIMIT: u64 = 30;

const RETRY_LIMIT: u32 = 5;

/// A turn that ran out of time is unlikely to fit on a replay, so it restarts only once.
const TIMEOUT_LIMIT: u32 = 1;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    Never,
    After(Duration),
    Restart,
}

/// Decides how a failed turn recovers: final refusals stop, a healthy provider's retryable
/// answer or an error of Krabb's own waits a few times, and transport or timeout faults restart
/// the plugin.
/// A hint beyond the wait limit ends the retries so the user can resend later.
pub(crate) fn retry(error: &(dyn std::error::Error + 'static), attempts: u32) -> Retry {
    if attempts > RETRY_LIMIT
        || error.is::<inference::Refused>()
        || error.is::<accounting::Blocked>()
    {
        return Retry::Never;
    }

    match core(error) {
        Some(
            krabb_core::Error::Denied(_) | krabb_core::Error::Limit(_) | krabb_core::Error::Json(_),
        ) => Retry::Never,

        Some(krabb_core::Error::Failed { failure, .. }) if !failure.kind.retryable() => {
            Retry::Never
        }

        Some(krabb_core::Error::Failed { failure, .. })
            if failure.kind == Kind::TimedOut && attempts > TIMEOUT_LIMIT =>
        {
            Retry::Never
        }

        Some(krabb_core::Error::Failed { failure, .. }) if failure.kind != Kind::TimedOut => {
            let backoff = super::retry_delay(attempts).as_secs();
            let wait = failure.retry_after_seconds.unwrap_or(backoff).max(backoff);

            if wait > WAIT_LIMIT {
                return Retry::Never;
            }

            Retry::After(Duration::from_secs(wait))
        }

        Some(_) => Retry::Restart,

        None if disconnected(error) => Retry::Restart,

        // Krabb's own errors say nothing about the provider, whose process also serves other
        // conversations: a restart here would cut off their replies.
        None => Retry::After(super::retry_delay(attempts)),
    }
}

/// Whether ERROR is a broken connection to a plugin's process.
fn disconnected(error: &(dyn std::error::Error + 'static)) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::UnexpectedEof
        )
    })
}

/// Whether a foreground task's failure came from a provider fault that needs a restart; the
/// task itself is reported through its notice, so only the provider is recovered.
pub(crate) fn restarts(failure: &tasks::Failure) -> bool {
    let cause = std::error::Error::source(failure).unwrap_or(failure);

    retry(cause, 1) == Retry::Restart
}

/// Describes a failed answer: actionable typed causes, otherwise the generic fallback.
/// A queued automatic retry replaces the advice to retry so the user does not resend.
pub(crate) fn reply(error: &(dyn std::error::Error + 'static), retrying: bool) -> String {
    let failure = classify(error);

    let detail = match core(error) {
        Some(krabb_core::Error::Denied(reason) | krabb_core::Error::Limit(reason)) => {
            Some(reason.clone())
        }

        Some(krabb_core::Error::Failed { message, .. }) if failure.kind != Kind::Unknown => {
            Some(message.clone())
        }

        _ if error.is::<inference::Refused>() || error.is::<accounting::Blocked>() => {
            Some(error.to_string())
        }

        _ => None,
    };

    if retrying {
        let detail =
            detail.map_or_else(|| "I've encountered an error while answering.".into(), sentence);

        return format!("{detail} I will retry automatically.");
    }

    let Some(detail) = detail else { return routing::ERROR.into() };

    let detail = sentence(detail);
    let problem = Problem::from_error(error);

    // A reason that already names its next action keeps it instead of a second one. Only
    // Krabb's own reasons, or a plugin's that names a Krabb command, are trusted to.
    if (problem.own() && diagnostics::acts(&detail)) || detail.contains("`krabb ") {
        return detail;
    }

    format!("{detail} {}", problem.next())
}

/// What a failure asks of the person, so every channel, client, and the CLI give the same
/// next step for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Problem {
    /// The provider does not have the model.
    Configuration,
    /// The provider rejected the request.
    Unsupported,
    /// The provider refused the credential.
    Credential,
    /// Krabb's own settings or permissions refused it.
    Policy,
    /// One of Krabb's own token, time, or context limits was reached.
    Limit,
    /// The provider's plan or credit ran out.
    Quota,
    /// The provider asked to slow down.
    Throttled,
    /// The provider or its network did not answer.
    Unavailable,
    /// Nothing more specific is known.
    Other,
}

impl Problem {
    /// Only typed provider failures and Krabb's own refusals are classified: a host error that
    /// merely shares an I/O kind, such as an IPC answer or a local file, says nothing about the
    /// provider.
    fn from_error(error: &(dyn std::error::Error + 'static)) -> Self {
        if error.is::<inference::Refused>() || error.is::<accounting::Blocked>() {
            return Self::Limit;
        }

        match core(error) {
            Some(krabb_core::Error::Failed { failure, .. }) if failure.validate().is_ok() => {
                Self::of(failure.kind)
            }

            Some(krabb_core::Error::Denied(_)) => Self::Policy,
            Some(krabb_core::Error::Limit(_)) => Self::Limit,
            _ => Self::Other,
        }
    }

    fn of(kind: Kind) -> Self {
        match kind {
            Kind::Missing => Self::Configuration,
            Kind::Invalid => Self::Unsupported,
            Kind::Denied => Self::Credential,
            Kind::Exhausted => Self::Quota,
            Kind::Throttled => Self::Throttled,
            Kind::Transient | Kind::TimedOut => Self::Unavailable,
            Kind::Cancelled | Kind::Uncertain | Kind::Unknown => Self::Other,
        }
    }

    /// Krabb's own reasons may name their own fix; a provider's text never replaces Krabb's.
    fn own(self) -> bool {
        matches!(self, Self::Policy | Self::Limit)
    }

    fn next(self) -> &'static str {
        match self {
            Self::Configuration => "Choose an available model with `krabb init provider`.",

            Self::Unsupported => {
                "Check the model and its settings with `krabb init provider`, then try again."
            }

            Self::Credential => "Sign in to the provider again with `krabb init provider`.",
            Self::Policy => "See what is allowed here with `/status`.",
            Self::Limit => "Raise the limit with `krabb config set`, then try again.",
            Self::Quota => "Check your plan or credit with the provider, then try again.",
            Self::Throttled => "Wait a moment, then try again.",
            Self::Unavailable => "Check the provider with `krabb status`, then try again.",
            Self::Other => "Please try again.",
        }
    }
}

/// The next step for a failure whose cause is known, so the CLI ends with the same advice a
/// channel would give; none when only a retry is known, or for a policy refusal, whose
/// `/status` exists only in a conversation.
pub(crate) fn next_step(error: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    match Problem::from_error(error) {
        Problem::Other | Problem::Policy => None,
        problem => Some(problem.next()),
    }
}

pub(crate) fn blocked(message: impl Into<String>) -> PluginError {
    krabb_core::Error::Denied(message.into()).into()
}

pub(crate) fn timeout() -> PluginError {
    Failure::new(Kind::TimedOut).error("The turn exceeded its time limit.").into()
}

pub(crate) fn settle(
    store: &mut state::Store,
    id: &str,
    error: &(dyn std::error::Error + 'static),
) -> std::io::Result<()> {
    let failure = classify(error);

    if store.task(id)?.status != state::TaskStatus::Running {
        return Ok(());
    }

    let replayable = store.task(id).is_ok_and(|task| !task.unsafe_step && !task.uncertain);

    if failure.kind.retryable() && replayable {
        return store.retry_task_after(id, failure, unix_seconds());
    }

    let reason = match core(error) {
        _ if error.is::<MissingTool>() => error.to_string(),
        _ if failure.kind == Kind::Unknown => routing::ERROR.into(),

        Some(krabb_core::Error::Denied(reason) | krabb_core::Error::Limit(reason)) => {
            reason.clone()
        }

        Some(krabb_core::Error::Failed { message, .. }) => message.clone(),
        _ => error.to_string(),
    };

    let checkpoint = store.task(id)?.checkpoint.clone();

    let block = |store: &mut state::Store| {
        store.checkpoint_task(
            id,
            &checkpoint,
            state::TaskStatus::Blocked,
            unix_seconds(),
            Some(&reason),
        )
    };

    if failure.kind != Kind::Uncertain {
        return block(store);
    }

    store.atomic(|store| {
        let task = store.tasks.get_mut(id).unwrap();

        task.uncertain = true;
        task.deferred = None;
        block(store)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_refusals_stop_and_healthy_providers_are_not_restarted() {
        let answered: PluginError = Failure::new(Kind::Denied).error("The key is invalid.").into();
        let unknown: PluginError = Failure::new(Kind::Unknown).error("Model failed.").into();
        let throttled: PluginError = Failure::new(Kind::Throttled).error("Slow down.").into();
        let stopped: PluginError = krabb_core::Error::Protocol("Plugin is stopped.".into()).into();
        let host: PluginError = "The channel stream receiver is unavailable.".into();
        let full: PluginError = std::io::Error::other("Task capacity is full.").into();
        let missing: PluginError = MissingTool("web_index".into()).into();

        let hinted: PluginError = Failure { kind: Kind::Throttled, retry_after_seconds: Some(20) }
            .error("Slow down.")
            .into();

        let long: PluginError = Failure { kind: Kind::Throttled, retry_after_seconds: Some(120) }
            .error("Slow down.")
            .into();

        let expired: PluginError = timeout();
        let denied: PluginError = blocked("Tools are disabled.");
        let limit: PluginError = krabb_core::Error::Limit("Too many tokens.".into()).into();
        let refused: PluginError = Box::new(inference::Refused("Context is too large.".into()));
        let budget: PluginError = Box::new(accounting::Blocked("Budget is used.".into()));
        let json: PluginError =
            krabb_core::Error::from(serde_json::from_str::<u8>("x").unwrap_err()).into();

        for error in [&answered, &unknown, &denied, &limit, &refused, &budget, &long, &json] {
            assert_eq!(retry(error.as_ref(), 1), Retry::Never, "{error}");
        }

        assert_eq!(retry(throttled.as_ref(), 1), Retry::After(Duration::from_secs(2)));
        assert_eq!(retry(throttled.as_ref(), RETRY_LIMIT), Retry::After(Duration::from_secs(30)));
        assert_eq!(retry(throttled.as_ref(), RETRY_LIMIT + 1), Retry::Never);
        assert_eq!(retry(hinted.as_ref(), 1), Retry::After(Duration::from_secs(20)));

        for error in [&expired, &stopped] {
            assert_eq!(retry(error.as_ref(), 1), Retry::Restart, "{error}");
        }

        for error in [&host, &full, &missing] {
            assert_eq!(retry(error.as_ref(), 1), Retry::After(Duration::from_secs(2)), "{error}");
        }

        assert_eq!(
            reply(answered.as_ref(), false),
            "The key is invalid. Sign in to the provider again with `krabb init provider`."
        );

        assert_eq!(reply(throttled.as_ref(), false), "Slow down. Wait a moment, then try again.");
        assert_eq!(reply(throttled.as_ref(), true), "Slow down. I will retry automatically.");
        assert_eq!(reply(unknown.as_ref(), false), routing::ERROR);
        assert_eq!(reply(host.as_ref(), false), routing::ERROR);

        assert_eq!(
            reply(host.as_ref(), true),
            "I've encountered an error while answering. I will retry automatically."
        );

        let stored: PluginError = Box::new(std::io::Error::other(krabb_core::Error::Limit(
            "The task's remaining allowance cannot cover a renewal.".into(),
        )));

        assert_eq!(classify(stored.as_ref()).kind, Kind::Exhausted);
        assert_eq!(retry(stored.as_ref(), 1), Retry::Never);

        assert_eq!(
            reply(stored.as_ref(), false),
            "The task's remaining allowance cannot cover a renewal. Raise the limit with \
             `krabb config set`, then try again."
        );

        assert_eq!(retry(expired.as_ref(), TIMEOUT_LIMIT + 1), Retry::Never);
        assert_eq!(retry(stopped.as_ref(), TIMEOUT_LIMIT + 1), Retry::Restart);
        assert_eq!(retry(host.as_ref(), RETRY_LIMIT + 1), Retry::Never);
    }

    #[test]
    fn each_kind_of_failure_gives_its_own_next_step() {
        let failed = |kind| -> PluginError { Failure::new(kind).error("It failed.").into() };
        let budget: PluginError = Box::new(accounting::Blocked("Budget is used.".into()));
        let limit: PluginError = krabb_core::Error::Limit("Too many tokens.".into()).into();
        let protocol: PluginError = krabb_core::Error::Protocol("Bad frame.".into()).into();

        let cases = [
            (failed(Kind::Missing), Problem::Configuration),
            (failed(Kind::Invalid), Problem::Unsupported),
            (failed(Kind::Denied), Problem::Credential),
            (blocked("Tools are disabled."), Problem::Policy),
            (budget, Problem::Limit),
            (limit, Problem::Limit),
            (failed(Kind::Exhausted), Problem::Quota),
            (failed(Kind::Throttled), Problem::Throttled),
            (failed(Kind::Transient), Problem::Unavailable),
            (failed(Kind::TimedOut), Problem::Unavailable),
            (protocol, Problem::Other),
        ];

        for (error, problem) in &cases {
            assert_eq!(Problem::from_error(error.as_ref()), *problem, "{error}");
        }
    }

    #[test]
    fn host_errors_that_share_an_io_kind_get_no_provider_advice() {
        let kinds = [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::InvalidData,
        ];

        for kind in kinds {
            let error: PluginError = std::io::Error::new(kind, "Unknown session.").into();

            assert_eq!(next_step(error.as_ref()), None, "{kind:?}");
        }
    }

    #[test]
    fn only_krabbs_own_reason_may_replace_its_next_step() {
        let own: PluginError = blocked("Approve it with `/approvals`.");
        let provider: PluginError =
            Failure::new(Kind::Denied).error("Fix this at https://example.com.").into();

        assert_eq!(reply(own.as_ref(), false), "Approve it with `/approvals`.");

        let codex: PluginError = Failure::new(Kind::Denied)
            .error("Codex is not signed in, so run `krabb codex login` first.")
            .into();

        assert_eq!(
            reply(codex.as_ref(), false),
            "Codex is not signed in, so run `krabb codex login` first."
        );

        assert_eq!(
            reply(provider.as_ref(), false),
            "Fix this at https://example.com. Sign in to the provider again with \
             `krabb init provider`."
        );
    }

    #[test]
    fn the_cli_gives_the_same_next_step_as_a_channel() {
        let denied: PluginError = Failure::new(Kind::Denied).error("The key is invalid.").into();
        let host: PluginError = blocked("Tools are disabled.");
        let unknown: PluginError = "Something broke.".into();

        assert!(reply(denied.as_ref(), false).ends_with(next_step(denied.as_ref()).unwrap()));
        assert_eq!(next_step(host.as_ref()), None);
        assert_eq!(next_step(unknown.as_ref()), None);
    }

    #[test]
    fn a_failed_foreground_task_restarts_only_a_faulty_provider() {
        let task = |source: PluginError| {
            tasks::Failure::new("task-1".into(), crate::state::TaskStatus::Blocked, source)
        };

        let crashed = std::io::Error::from(std::io::ErrorKind::BrokenPipe);

        assert!(restarts(&task(crashed.into())));
        assert!(!restarts(&task(MissingTool("web_index".into()).into())));
        assert!(!restarts(&task(std::io::Error::other("Task capacity is full.").into())));
        assert!(!restarts(&task(blocked("Tools are disabled."))));
        assert!(!restarts(&task(Failure::new(Kind::Denied).error("The key is invalid.").into())));
    }
}
