//! Applies a personality change the provider asked for while it held its call.

use super::*;

/// Makes the personality change PENDING asked for while the provider held its call, as the
/// turn's caller, and returns what to tell the person. A cancel or the turn's deadline drops the
/// draft before it saves, leaving the files as they were.
#[allow(clippy::too_many_arguments)]
pub(super) async fn deferred_change(
    provider: &Live,
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    approvals: &Arc<AsyncMutex<approval::Gate>>,
    stop: &Stop,
    cancel: &Cancellation,
    deadline: tokio::time::Instant,
    model: &str,
    call: &mut u64,
    channel: &str,
    chat: &str,
    thread: Option<&str>,
    session: &str,
    tools_enabled: bool,
    handed_off: bool,
    pending: personality::Deferred,
    changed: &std::sync::atomic::AtomicBool,
) -> String {
    // A background task may take the provider for a long run, so the draft would only time out.
    if handed_off {
        return "The personality did not change, because the work continues in the background. \
                Ask again once it is done."
            .into();
    }

    let caller = slash::Caller {
        integration: channel,
        chat,
        thread,
        session,
        sender: None,
        tools: tools_enabled,
        owner: false,
        private: false,
        origin: slash::Origin::Tool,
        grant: pending.grant,
    };

    *call = call.saturating_add(1);

    let change = personality::change(
        plugins,
        sessions,
        approvals,
        stop,
        &provider.hello.id,
        model,
        *call,
        &caller,
        &pending.wishes,
        changed,
    );

    tokio::select! {
        outcome = change => outcome,

        () = cancel.cancelled() => "The personality change was cancelled, so nothing changed.".into(),

        () = tokio::time::sleep_until(deadline) => {
            "The reply ran out of time before the personality change, so nothing changed.".into()
        }
    }
}
