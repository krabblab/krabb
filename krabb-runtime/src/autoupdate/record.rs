//! What scheduled updates last saw and did, kept in the home for status, doctor, and the daemon.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "updates/schedule.json";
const LOCK: &str = ".schedule.lock";
const LIMIT: u64 = 64 * 1024;

/// The most answers kept for conversations that have not heard them yet; the oldest go first.
const ANSWERS: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Record {
    /// The newest release on the channel, when it is newer than this Krabb.
    pub available: Option<String>,
    pub checked: u64,
    /// Checks that failed in a row, which space out the next ones.
    pub failures: u32,
    pub next_check: u64,
    pub paused: bool,
    pub snoozed: u64,
    pub held: Option<Hold>,
    /// The release a person rolled back from, which the schedule never installs again.
    pub skipped: Option<String>,
    /// When the window last tried opened, so each window tries once and missed ones never replay.
    pub attempted: u64,
    pub outcome: Option<Outcome>,
    /// How each update a conversation asked for with `/update` ended, by conversation, until
    /// the daemon tells it. They stay apart from the schedule's outcome, so neither replaces the
    /// other.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, Outcome>,
}

/// Why scheduled updates wait for a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Hold {
    Failed,
    Approval,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Outcome {
    pub kind: Kind,
    pub version: String,
    pub text: String,
    pub at: u64,
    #[serde(default)]
    pub reported: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Available,
    Updated,
    Deferred,
    Approval,
    Failed,
    Refused,
    Pinned,
}

impl Record {
    /// Whether scheduled updates may run at NOW, or the reason they wait.
    pub(crate) fn waiting(&self, now: u64) -> Option<String> {
        if self.paused {
            return Some("paused until `krabb update --resume`".into());
        }

        match self.held {
            Some(Hold::Failed) => {
                return Some(
                    "held after a failed update, until `krabb update` or `--resume`".into(),
                );
            }

            Some(Hold::Approval) => {
                return Some("waiting for you to approve new access with `krabb update`".into());
            }

            None => {}
        }

        let skipped =
            self.available.as_ref().filter(|version| self.skipped.as_ref() == Some(version));

        if let Some(version) = skipped {
            return Some(format!("skipping {version}, which you rolled back from"));
        }

        (self.snoozed > now)
            .then(|| format!("snoozed until {}", krabb_date::format_datetime_local(self.snoozed)))
    }
}

/// TEXT without the credentials a release address may carry, such as `user:token@`, since
/// outcomes go to a chat.
pub(crate) fn redacted(text: &str) -> String {
    let mut rest = text;
    let mut clean = String::with_capacity(text.len());

    while let Some(scheme) = rest.find("://") {
        let (head, tail) = rest.split_at(scheme + 3);
        let host = tail.find(['/', ' ', '\n']).unwrap_or(tail.len());

        clean.push_str(head);

        match tail[..host].rfind('@') {
            Some(at) => rest = &tail[at + 1..],
            None => rest = tail,
        }
    }

    clean.push_str(rest);
    clean
}

/// Why scheduled updates wait for a person, if they do: after a failed update or for new access.
pub(crate) fn held(root: &Path) -> Option<String> {
    let record = load(root);

    record.held.and(record.waiting(crate::now()))
}

pub(crate) fn load(root: &Path) -> Record {
    let path = crate::home::at(root, FILE);

    match krabb_file::load(&path, LIMIT) {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(%error, "The scheduled update record is unreadable, so it starts over.");
            Record::default()
        }),

        Ok(None) => Record::default(),

        Err(error) => {
            tracing::warn!(%error, "The scheduled update record could not be read.");
            Record::default()
        }
    }
}

/// Applies CHANGE to the record under its lock, since the daemon and commands both write it.
pub(crate) fn change(root: &Path, change: impl FnOnce(&mut Record)) -> std::io::Result<Record> {
    let path = crate::home::at(root, FILE);
    let folder = path.parent().unwrap_or(root).to_path_buf();

    std::fs::create_dir_all(&folder)?;

    let _lock = crate::locks::lock_at_timeout(&folder, LOCK, std::time::Duration::from_secs(5))?;
    let mut record = load(root);

    change(&mut record);
    krabb_file::save(&path, serde_json::to_vec_pretty(&record)?)?;

    Ok(record)
}

/// Records what a scheduled update did. The same outcome for the same version is sent once,
/// though it still holds the schedule and keeps its latest time and text.
pub(crate) fn report(root: &Path, kind: Kind, version: &str, text: &str) -> std::io::Result<()> {
    let text = redacted(text);

    change(root, |record| {
        record.held = match kind {
            Kind::Failed => Some(Hold::Failed),
            Kind::Approval => Some(Hold::Approval),
            Kind::Updated => None,
            _ => record.held,
        };

        let reported = record.outcome.as_ref().is_some_and(|outcome| {
            outcome.reported && outcome.kind == kind && outcome.version == version
        });

        record.outcome =
            Some(Outcome { kind, version: version.to_owned(), text, at: crate::now(), reported });
    })
    .map(drop)
}

/// Records how an update SESSION asked for with `/update` ended, for that conversation. A person
/// asked for it, so like `krabb update` it never holds the schedule, and only an installed
/// release clears a hold.
pub(crate) fn answer(
    root: &Path,
    session: &str,
    kind: Kind,
    version: &str,
    text: &str,
) -> std::io::Result<()> {
    let text = redacted(text);

    change(root, |record| {
        if kind == Kind::Updated && version != crate::VERSION {
            record.held = None;
        }

        let outcome =
            Outcome { kind, version: version.to_owned(), text, at: crate::now(), reported: false };

        record.answers.insert(session.to_owned(), outcome);

        while record.answers.len() > ANSWERS {
            let oldest = record.answers.iter().min_by_key(|(_, outcome)| outcome.at);
            let Some(oldest) = oldest.map(|(session, _)| session.clone()) else {
                break;
            };

            record.answers.remove(&oldest);
        }
    })
    .map(drop)
}
