use serde::Serialize;
use serde_json::{Value, json};

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use super::{
    fixture::{Daemon, Entry, Local, Pace, now, size},
    process,
    report::{Idle, Inference, Recovery, Report, Spread, Storage, millis},
};

/// The reference load: how much work runs and how long the model takes for it.
#[derive(Clone, Debug, Serialize)]
pub struct Scale {
    pub background: usize,
    pub foreground: usize,
    pub controls: usize,
    pub interrupted: usize,
    /// Times the load repeats, so memory growth over a longer run shows.
    pub rounds: usize,
    /// Seconds the host stays idle before and while idle use is sampled.
    pub idle: u64,
    /// Minutes a soak keeps repeating the load, its rounds included, or none.
    pub minutes: u64,
    pub pace: Pace,
}

impl Scale {
    /// The documented reference load.
    pub const REFERENCE: Self = Self {
        background: 8,
        foreground: 6,
        controls: 16,
        interrupted: 2,
        rounds: 3,
        idle: 10,
        minutes: 0,
        pace: Pace { answer: 200, step: 2_000, local: None },
    };

    /// A short run that keeps the harness working in every test run.
    pub const SMOKE: Self = Self {
        background: 3,
        foreground: 2,
        controls: 4,
        interrupted: 1,
        rounds: 2,
        idle: 1,
        minutes: 0,
        pace: Pace { answer: 20, step: 300, local: None },
    };

    /// The reference load against a real local model, repeated for MINUTES. The pace only
    /// bounds waits and spaces requests, since the model sets its own times.
    pub fn soak(local: Local, minutes: u64) -> Self {
        Self {
            minutes,
            pace: Pace { answer: 5_000, step: 20_000, local: Some(local) },
            ..Self::REFERENCE
        }
    }

    fn limit(&self) -> Duration {
        let steps = (self.background + self.interrupted) as u64 * self.pace.step;

        Duration::from_millis(steps * 4).max(Duration::from_secs(60))
    }
}

pub async fn run(scale: Scale) -> Report {
    let mut daemon = Daemon::new(scale.pace.clone()).await;
    let startup = millis(daemon.start().await);

    let idle = idle(&daemon, scale.idle).await;
    let before = size(&daemon.home);
    let mut load = Load::default();
    let mut rounds = Vec::new();

    let mut available = process::available();
    let soak = Instant::now() + Duration::from_secs(scale.minutes * 60);
    let mut round = 0;

    // A soak keeps going past the rounds until its time is up, so slow growth shows.
    while round < scale.rounds || Instant::now() < soak {
        round += 1;

        load.add(round_of(&daemon, &scale, round * 1_000).await);
        rounds.push(process::sample(daemon.pid()));
        available = available.into_iter().chain(process::available()).min();
    }

    let peak = process::sample(daemon.pid());
    let after = size(&daemon.home);
    let recovery = recover(&mut daemon, &scale, round + 1).await;
    let inference = inference(&daemon.ledger());

    daemon.finish().await;

    Report {
        version: env!("CARGO_PKG_VERSION"),
        target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        workload: scale,
        startup,
        idle,
        control: Spread::of(load.control),
        listing: Spread::of(load.listing),
        foreground_wait: Spread::of(load.foreground),
        background_wait: Spread::of(load.background),
        rounds,
        peak,
        storage: Storage { before, after },
        recovery,
        inference,
        available,
    }
}

/// The local model's own time per reply, the first one cold, so it can be told apart from
/// the host's waits; none with the scripted model.
fn inference(ledger: &[Entry]) -> Option<Inference> {
    let took = ledger
        .iter()
        .filter(|entry| entry.phase == "inferred")
        .map(|entry| entry.took)
        .collect::<Vec<_>>();

    let cold = *took.first()?;
    let warm = (took.len() > 1).then(|| Spread::of(took[1..].to_vec()));

    Some(Inference { cold, warm })
}

async fn idle(daemon: &Daemon, seconds: u64) -> Idle {
    let window = Duration::from_secs(seconds);

    // Startup work such as plugin activation must finish before idle use is sampled.
    tokio::time::sleep(window).await;

    let first = process::sample(daemon.pid());

    tokio::time::sleep(window).await;

    let last = process::sample(daemon.pid());

    let host_cpu_per_minute = first
        .zip(last)
        .map(|(first, last)| (last.host.cpu.saturating_sub(first.host.cpu)) * 60 / seconds.max(1));

    Idle { usage: last, host_cpu_per_minute }
}

/// Milliseconds measured over every round.
#[derive(Default)]
struct Load {
    control: Vec<u64>,
    listing: Vec<u64>,
    foreground: Vec<u64>,
    background: Vec<u64>,
}

impl Load {
    fn add(&mut self, round: Load) {
        self.control.extend(round.control);
        self.listing.extend(round.listing);
        self.foreground.extend(round.foreground);
        self.background.extend(round.background);
    }
}

/// Runs the load once, numbering its requests from BASE so rounds never share a label.
async fn round_of(daemon: &Daemon, scale: &Scale, base: usize) -> Load {
    let mut submitted = HashMap::new();
    let mut tasks = Vec::new();

    for index in base + 1..=base + scale.background {
        let label = format!("background-{index}");

        submitted.insert(label.clone(), now());
        tasks.push(daemon.submit(&label, &format!("Please run {label}.")).await);
    }

    let foreground = async {
        for index in base + 1..=base + scale.foreground {
            let label = format!("foreground-{index}");

            submitted.insert(label.clone(), now());
            daemon.submit(&label, &format!("Please answer {label}.")).await;

            tokio::time::sleep(Duration::from_millis(scale.pace.step / 2)).await;
        }
    };

    // Foreground requests arrive while controls run, so both meet the same busy workers.
    let controls = async {
        tokio::time::timeout(scale.limit(), controls(daemon, scale, base))
            .await
            .unwrap_or_else(|_| panic!("Task controls did not finish: {:?}", daemon.ledger()))
    };

    let ((control, listing), ()) = tokio::join!(controls, foreground);

    finished(daemon, &tasks, scale.limit()).await;

    let answered = |ledger: &[Entry]| {
        (base + 1..=base + scale.foreground).all(|index| {
            let label = format!("foreground-{index}");
            ledger.iter().any(|entry| entry.label == label && entry.phase == "answer")
        })
    };

    daemon.until("foreground answers", scale.limit(), answered).await;

    let ledger = daemon.ledger();

    let background =
        |label: &str| submitted.contains_key(label).then(|| classified(&ledger, label)).flatten();

    Load {
        control,
        listing,
        foreground: waits(&ledger, "answer", |label| submitted.get(label).copied()),
        background: waits(&ledger, "work", background),
    }
}

/// Pauses each running background step once and resumes it, timing each acknowledgement.
/// Controlling a task only once lets every task finish while the load runs.
async fn controls(daemon: &Daemon, scale: &Scale, base: usize) -> (Vec<u64>, Vec<u64>) {
    let mut control = Vec::new();

    let mut listing = Vec::new();
    let mut paused_once = std::collections::BTreeSet::new();
    let mut sent = 0;

    while control.len() < scale.controls {
        let started = Instant::now();
        let items = daemon.rpc("task.list", json!({})).await.unwrap()["items"].clone();

        listing.push(millis(started.elapsed()));

        let items = items.as_array().cloned().unwrap_or_default();

        // Only background steps are controlled, never foreground turns or classification.
        let background = |task: &&Value| {
            task["goal"].as_str().is_some_and(|goal| goal.starts_with("Run background-"))
        };

        let paused = items.iter().filter(background).filter(|task| task["status"] == "paused");

        let active = items.iter().filter(background).find(|task| {
            task["status"] == "running" && !paused_once.contains(task["id"].as_str().unwrap_or(""))
        });

        if let Some(task) = active {
            paused_once.insert(task["id"].as_str().unwrap_or_default().to_owned());
        }

        let targets = paused
            .map(|task| (task, "resume"))
            .chain(active.map(|task| (task, "pause")))
            .collect::<Vec<_>>();

        if targets.is_empty() && items.iter().all(terminal) {
            break;
        }

        for (task, action) in targets {
            sent += 1;

            let command = json!({"id":format!("control-{}", base + sent), "action":action,
                "revision":task["revision"]});

            let started = Instant::now();
            let answer = daemon.rpc("task.control", json!({"id":task["id"], "command":command}));

            // A task may change between the listing and the control; only timing matters here.
            let _ = answer.await;

            control.push(millis(started.elapsed()));
        }

        tokio::time::sleep(Duration::from_millis(scale.pace.step / 4)).await;
    }

    resume_all(daemon, scale.limit()).await;

    (control, listing)
}

async fn resume_all(daemon: &Daemon, limit: Duration) {
    let deadline = Instant::now() + limit;

    // A pausing task becomes paused only once its step stops, so it is resumed after that.
    while Instant::now() < deadline {
        let items = daemon.rpc("task.list", json!({})).await.unwrap()["items"].clone();
        let items = items.as_array().cloned().unwrap_or_default();

        if !items.iter().any(|task| matches!(task["status"].as_str(), Some("paused" | "pausing"))) {
            return;
        }

        for task in items.iter().filter(|task| task["status"] == "paused") {
            let id = task["id"].as_str().unwrap_or_default();

            let command = json!({"id":format!("resume-{id}-{}", task["revision"]),
                "action":"resume", "revision":task["revision"]});

            let _ = daemon.rpc("task.control", json!({"id":task["id"], "command":command})).await;
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let items = daemon.rpc("task.list", json!({})).await.unwrap();

    panic!("Paused tasks did not resume: {items}");
}

fn terminal(task: &Value) -> bool {
    matches!(task["status"].as_str(), Some("completed" | "cancelled" | "failed"))
}

async fn finished(daemon: &Daemon, tasks: &[String], limit: Duration) {
    let reached = tokio::time::timeout(limit, async {
        loop {
            let items = daemon.rpc("task.list", json!({})).await.unwrap()["items"].clone();

            let done = tasks.iter().all(|id| {
                items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|task| task["id"] == id.as_str() && terminal(task))
            });

            if done {
                break;
            }

            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;

    if reached.is_err() {
        panic!(
            "Background tasks did not finish: {:?}\n{}",
            daemon.ledger(),
            daemon.diagnosis().await
        );
    }
}

/// The LABELS whose tasks have not finished yet.
async fn unfinished(daemon: &Daemon, labels: &[String]) -> Vec<String> {
    let items = daemon.rpc("task.list", json!({})).await.unwrap()["items"].clone();

    labels
        .iter()
        .filter(|label| {
            items.as_array().into_iter().flatten().any(|task| {
                task["goal"].as_str().is_some_and(|goal| goal.contains(&format!("{label} ")))
                    && !terminal(task)
            })
        })
        .cloned()
        .collect()
}

fn classified(ledger: &[Entry], label: &str) -> Option<u128> {
    ledger
        .iter()
        .find(|entry| entry.label == label && entry.phase == "classify")
        .map(|entry| entry.at)
}

/// For each label, the time from START until the model first saw it in PHASE.
fn waits(ledger: &[Entry], phase: &str, start: impl Fn(&str) -> Option<u128>) -> Vec<u64> {
    let mut first = HashMap::new();

    for entry in ledger.iter().filter(|entry| entry.phase == phase) {
        first.entry(entry.label.as_str()).or_insert(entry.at);
    }

    first
        .into_iter()
        .filter_map(|(label, at)| u64::try_from(at.checked_sub(start(label)?)?).ok())
        .collect()
}

/// Kills the host while tasks run, then times its restart and the tasks' return to work.
async fn recover(daemon: &mut Daemon, scale: &Scale, round: usize) -> Recovery {
    let mut tasks = Vec::new();

    let first = round * 1_000 + 1;
    let labels = (first..first + scale.interrupted).map(|index| format!("background-{index}"));
    let labels = labels.collect::<Vec<_>>();

    for label in &labels {
        tasks.push(daemon.submit(label, &format!("Please run {label}.")).await);
    }

    // Every task must be promoted to background work, so its goal names its label, and at
    // least one must be mid-step when the host dies.
    let started = |ledger: &[Entry]| {
        let promoted = labels.iter().all(|label| classified(ledger, label).is_some());
        let working =
            ledger.iter().any(|entry| labels.contains(&entry.label) && entry.phase == "work");

        promoted && working
    };

    daemon.until("interrupted tasks to start", scale.limit(), started).await;

    // Only tasks still unfinished at the kill have work to resume.
    let labels = unfinished(daemon, &labels).await;

    daemon.kill().await;

    let before = daemon.ledger().len();

    let restart = millis(daemon.start().await);
    let restarted = now() - u128::from(restart);

    let resumed = |ledger: &[Entry]| {
        labels.iter().all(|label| {
            ledger[before.min(ledger.len())..]
                .iter()
                .any(|entry| entry.label == *label && entry.phase == "work")
        })
    };

    daemon.until("interrupted tasks to resume", scale.limit(), resumed).await;

    // Each task counts from its first step after the restart; the slowest one sets the time.
    let ledger = daemon.ledger();

    let resume = labels
        .iter()
        .filter_map(|label| {
            ledger[before..].iter().find(|entry| entry.label == *label && entry.phase == "work")
        })
        .map(|entry| entry.at.saturating_sub(restarted))
        .max()
        .unwrap_or_default();

    finished(daemon, &tasks, scale.limit()).await;

    Recovery { restart, resume: u64::try_from(resume).unwrap_or(u64::MAX) }
}
