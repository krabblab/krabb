//! Scheduled updates: periodic release checks, and updates run in the maintenance window
//! through the same transaction as `krabb update`.

pub(crate) mod command;
pub(crate) mod launch;
mod notice;
pub(crate) mod record;
pub(crate) mod window;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tracing::{info, warn};

use crate::{Config, VERSION, releases, state};

use record::{Kind, Outcome, Record};
use window::Window;

/// How often a release check runs, give or take JITTER, so homes never check together.
const EVERY: u64 = 6 * 3_600;
const JITTER: u64 = 30 * 60;

/// The first wait after a failed check, doubled on each failure up to a day.
const BACKOFF: u64 = 15 * 60;
const BACKOFF_LIMIT: u64 = 24 * 3_600;

/// How soon the pass after a daemon start comes back, for the outcome of the update that
/// restarted it.
const SETTLE: u64 = 2 * 60;

/// The longest the loop sleeps, so settings changed while it sleeps apply within the hour.
const NAP: u64 = 3_600;

pub(crate) async fn run_loop(
    home: PathBuf,
    sessions: Arc<Mutex<state::Store>>,
    stop: Arc<crate::Stop>,
) {
    let signal = Arc::clone(&stop);

    paced(stop, move || tick(&home, &sessions, &signal, crate::now())).await;
}

/// Runs PASS, then sleeps for the seconds it returns, until STOP.
async fn paced(stop: Arc<crate::Stop>, pass: impl Fn() -> u64 + Send + Sync + 'static) {
    let pass = Arc::new(pass);

    // An update finishes recording its outcome after the new daemon starts, so the first pass
    // after a start comes back soon to send it.
    let mut first = true;

    loop {
        // A pass on a daemon that is already stopping would only post notices and check the
        // network while plugins shut down.
        if stop.is_signaled() {
            return;
        }

        let pass = Arc::clone(&pass);

        // A pass may wait on a release check, which cannot be interrupted, so a stop leaves it to
        // finish on its own instead of holding the daemon until the check returns.
        let wait = tokio::select! {
            _ = stop.notified() => return,

            wait = tokio::task::spawn_blocking(move || pass()) => wait.unwrap_or(NAP),
        };

        let wait = if first { wait.min(SETTLE) } else { wait };

        first = false;

        tokio::select! {
            _ = stop.notified() => return,

            _ = tokio::time::sleep(Duration::from_secs(wait.max(60))) => {}
        }
    }
}

/// One pass: report the last outcome, check for a release when due, and start a scheduled
/// update inside an open window. Returns how many seconds to sleep.
fn tick(home: &Path, sessions: &Mutex<state::Store>, stop: &crate::Stop, now: u64) -> u64 {
    let config = match crate::load_config_at(home) {
        Ok(config) => config,

        Err(error) => {
            warn!(%error, "Scheduled updates wait for a configuration that loads.");
            return NAP;
        }
    };

    report(home, &config, sessions);

    if config.updates.krabb == "off" {
        return NAP;
    }

    let mut record = record::load(home);

    if now >= record.next_check {
        record = check(home, &config, now);
    }

    let until_check = record.next_check.saturating_sub(now);

    // A pass that outlived a stop still records what it found, but never starts an update on a
    // daemon that is already going away. A package manager's Krabb only hears of releases.
    if config.updates.krabb != "auto" || stop.is_signaled() || crate::managed::current().is_some() {
        return until_check.min(NAP);
    }

    let until_window = start(home, &config, &record, now);

    until_check.min(until_window).min(NAP)
}

/// The record to go on with after a check whose result could not be saved. The saved one still
/// says a check is due, so without a wait of its own every pass would ask the release server
/// again, a minute apart, for as long as saving fails.
fn unsaved(home: &Path, now: u64) -> Record {
    let mut record = record::load(home);

    record.next_check = now + backoff(record.failures.saturating_add(1));

    record
}

/// Checks the channel for a newer release and records what it found, spacing failed checks.
fn check(home: &Path, config: &Config, now: u64) -> Record {
    let pin = config.updates.pin.as_deref();

    // Builds from a branch follow commits, not releases, and update by hand.
    let found = match crate::channel::current().map(|record| record.channel) {
        Ok(channel) if channel.branch().is_some() => Ok(Found::default()),
        Ok(channel) => find(channel, pin).map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };

    let changed = record::change(home, |record| match &found {
        Ok(found) => {
            record.available = found.installable.clone();
            record.checked = now;
            record.failures = 0;
            record.next_check = now + EVERY - JITTER + spread(2 * JITTER);
        }

        Err(_) => {
            record.failures = record.failures.saturating_add(1);
            record.next_check = now + backoff(record.failures);
        }
    });

    let record = changed.unwrap_or_else(|error| {
        warn!(%error, "The scheduled update record could not be saved.");
        unsaved(home, now)
    });

    // One outcome per check, so the record's one slot never alternates and resends: a newer
    // line is news only while the pinned line has nothing to install.
    let beyond = found.as_ref().ok().and_then(|found| found.beyond.clone());

    if let (Some(newest), Some(line), None) = (beyond, pin, &record.available) {
        let _ = record::report(home, Kind::Pinned, &newest, &held_back(&newest, line));
    }

    match (&found, &record.available) {
        (Err(error), _) => {
            warn!(%error, failures = record.failures, "Update check failed, and it will retry later.");
        }

        (Ok(_), Some(version))
            if config.updates.krabb == "check" || crate::managed::current().is_some() =>
        {
            let text = format!(
                "Krabb {version} is available, and you run {VERSION}. Update with `{}`.",
                command(version, pin)
            );

            if let Err(error) = record::report(home, Kind::Available, version, &text) {
                warn!(%error, "The available update could not be recorded.");
            }
        }

        (Ok(_), _) => {}
    }

    record
}

/// What a check found: the newest release this home may install, and a newer one past its pin.
#[derive(Default)]
pub(crate) struct Found {
    pub installable: Option<String>,
    pub beyond: Option<String>,
}

/// Looks for releases newer than this Krabb on CHANNEL, keeping a pinned home on its line.
pub(crate) fn find(
    channel: crate::channel::Channel,
    pin: Option<&str>,
) -> Result<Found, crate::PluginError> {
    let prereleases = channel.prereleases();
    let newer = |version: &String| releases::compare(version, VERSION).is_gt();

    let Some(line) = pin else {
        return Ok(Found {
            installable: releases::latest(prereleases)?.filter(newer),
            beyond: None,
        });
    };

    let installable = releases::latest_on(prereleases, line)?.filter(newer);

    // A newer line is only news, so failing to learn of it never fails the check.
    let newest = releases::latest(prereleases).ok().flatten().filter(newer);
    let beyond = newest.filter(|version| !pinned(version, line));

    Ok(Found { installable, beyond })
}

/// The command that installs VERSION. A manual update leaves a pin's line, so a pinned home
/// names the version.
pub(crate) fn command(version: &str, pin: Option<&str>) -> String {
    if let Some(manager) = crate::managed::current().filter(|manager| !manager.update.is_empty()) {
        return manager.update;
    }

    match pin {
        Some(_) => format!("krabb update {version}"),
        None => "krabb update".to_owned(),
    }
}

/// Starts the scheduled update when a window is open and nothing holds it, once per window.
/// Returns how many seconds until the next window opens.
fn start(home: &Path, config: &Config, record: &Record, now: u64) -> u64 {
    let Ok(window) = Window::parse(&config.updates.window) else {
        return NAP;
    };

    let zone = config.update_timezone();
    let instant =
        jiff::Timestamp::from_second(now.try_into().unwrap_or(i64::MAX)).unwrap_or_default();

    let next = window
        .next(instant, &zone)
        .map_or(NAP, |start| u64::try_from(start.as_second()).unwrap_or(now).saturating_sub(now));

    // An installation that moved some other way already runs what was found.
    let available =
        record.available.as_ref().filter(|version| releases::compare(version, VERSION).is_gt());

    let Some(version) = available else {
        return next;
    };

    if let Some(reason) = record.waiting(now) {
        info!(%version, reason, "A scheduled update waits.");
        return next;
    }

    let Some((start, _)) = window.around(instant, &zone) else {
        return next;
    };

    let opened = u64::try_from(start.as_second()).unwrap_or_default();

    // Each window tries once, so a deferred or refused update waits for the next one.
    if record.attempted == opened {
        return next;
    }

    if let Err(error) = record::change(home, |record| record.attempted = opened) {
        warn!(%error, "The scheduled update was not started, since its attempt could not be saved.");
        return next;
    }

    match launch::start(home) {
        Ok(()) => info!(%version, "Scheduled update started."),
        Err(error) => warn!(%error, %version, "The scheduled update could not start."),
    }

    next
}

/// How often, and for how long, a running daemon looks for the outcome of an update a
/// conversation asked for. An update that installs restarts the daemon, whose first passes report
/// it; one that stops early leaves this daemon running to report it.
const FOLLOW_EVERY: Duration = Duration::from_secs(5);

const FOLLOW_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Reports the outcome of the update SESSION asked for at STARTED as soon as it is saved, and
/// says so when none comes, since an update that could not even start records nothing.
pub(crate) async fn follow(
    home: PathBuf,
    sessions: Arc<Mutex<state::Store>>,
    session: String,
    started: u64,
) {
    let deadline = tokio::time::Instant::now() + FOLLOW_LIMIT;

    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(FOLLOW_EVERY).await;

        let saved =
            record::load(&home).answers.get(&session).is_some_and(|outcome| outcome.at >= started);

        if !saved {
            continue;
        }

        answers(&home, &sessions);

        return;
    }

    warn!(session, "The update a conversation asked for never reported back.");

    let text = "The update did not report back.\nSee what happened with `krabb status` or in the \
                log on Krabb's machine.";

    if let Ok(mut store) = sessions.lock() {
        let _ = store.host_notice(&session, &format!("update-silent-{started}"), text);
    }
}

/// Serializes reports, so the daemon's pass and a conversation waiting on its `/update` never
/// both send one outcome.
static REPORTING: Mutex<()> = Mutex::new(());

/// Sends each conversation the answer to its `/update`, then logs the schedule's last outcome
/// once and sends it to the one configured target.
fn report(home: &Path, config: &Config, sessions: &Mutex<state::Store>) {
    let _reporting = REPORTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let record = record::load(home);

    answer(home, sessions, &record.answers);

    let Some(outcome) = record.outcome.filter(|outcome| !outcome.reported) else {
        return;
    };

    let outcome = with_closed(home, outcome);

    match outcome.kind {
        Kind::Updated | Kind::Available => info!(version = %outcome.version, "{}", outcome.text),
        _ => warn!(version = %outcome.version, "{}", outcome.text),
    }

    if let Some(target) = config.updates.notify.as_deref() {
        notice::send(config, sessions, target, &outcome);
    }

    let _ = record::change(home, |record| {
        if let Some(saved) = record.outcome.as_mut().filter(|saved| saved.at == outcome.at) {
            saved.reported = true;
        }
    });
}

/// Sends only the conversations their answers, for a daemon waiting on an update it started,
/// which leaves the schedule's outcome to its own pass and target.
fn answers(home: &Path, sessions: &Mutex<state::Store>) {
    let _reporting = REPORTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    answer(home, sessions, &record::load(home).answers);
}

/// OUTCOME with the channels that are closed, answer in groups only, or are open to everybody,
/// when it reports an installed release. The daemon that sends it adds them, not the update that saved it, because
/// an update that started from a release before 0.2.0 cannot know about them.
fn with_closed(home: &Path, mut outcome: Outcome) -> Outcome {
    if outcome.kind != Kind::Updated {
        return outcome;
    }

    let (Ok(config), Ok(lock)) = (crate::load_config_at(home), crate::load_lock_at(home)) else {
        return outcome;
    };

    let closed = crate::admission::closed(&config, &lock);
    let grouped = crate::admission::grouped(&config, &lock);

    let open = crate::admission::open(&config, &lock);

    if let Some(summary) = crate::admission::summary(&closed, &grouped, &open) {
        outcome.text = format!("{}\n{summary}", outcome.text);
    }

    outcome
}

/// Tells each conversation how the update it asked for ended, then forgets the answer.
fn answer(home: &Path, sessions: &Mutex<state::Store>, answers: &BTreeMap<String, Outcome>) {
    // Every pass comes here, and the record is rewritten only when there is news.
    if answers.is_empty() {
        return;
    }

    for (session, outcome) in answers {
        let outcome = &with_closed(home, outcome.clone());

        match outcome.kind {
            Kind::Updated => info!(session, version = %outcome.version, "{}", outcome.text),
            _ => warn!(session, version = %outcome.version, "{}", outcome.text),
        }

        notice::answer(sessions, session, outcome);
    }

    // Only the answers sent here go, since another may have arrived meanwhile.
    let _ = record::change(home, |record| {
        record
            .answers
            .retain(|session, saved| answers.get(session).is_none_or(|sent| sent.at != saved.at));
    });
}

/// Why VERSION waits for a person: it leaves the release line PIN.
pub(crate) fn held_back(version: &str, pin: &str) -> String {
    format!(
        "Krabb {version} is out, and scheduled updates stay on {pin}. Update with `krabb update \
         {version}` when you are ready."
    )
}

/// Whether VERSION is on the release line PIN names, such as `0.2` for every 0.2 release.
pub(crate) fn pinned(version: &str, pin: &str) -> bool {
    version == pin || version.strip_prefix(pin).is_some_and(|rest| rest.starts_with(['.', '-']))
}

fn backoff(failures: u32) -> u64 {
    let doubled = BACKOFF.saturating_mul(1 << failures.saturating_sub(1).min(16));

    doubled.min(BACKOFF_LIMIT) + spread(BACKOFF)
}

/// A random number of seconds below SPAN.
fn spread(span: u64) -> u64 {
    let mut bytes = [0; 8];

    if getrandom::fill(&mut bytes).is_err() || span == 0 {
        return 0;
    }

    u64::from_le_bytes(bytes) % span
}

#[cfg(test)]
mod tests;
