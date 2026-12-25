//! Undoes an import that failed or was cut off by a closed terminal, a crash, or power loss.
//!
//! An import saves what it is about to change, then a record of it, before the first change. The
//! next command or daemon start that finds the record, while no import holds the lock, puts the
//! home back as it was, or keeps the import when everything was already in place. The lock is the
//! one updates hold, so neither starts while the other works.

use super::plan::{self, PluginChange};
use super::*;

use krabb_migrations::recovery;
use toml_edit::{DocumentMut, Item, TableLike};

/// Below the updates folder, which backups and moves already leave out.
const FOLDER: &str = "updates/import";
const RECORD: &str = "record.json";
const LOCK: &str = ".update.lock";
const LIMIT: u64 = 8 * 1024 * 1024;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// How far an import got.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// The home may be a mix of before and after, so it goes back.
    Changing,
    /// Settings and plugins are all in place, and only a restart may be missing.
    Placed,
}

/// What an import changes, as it was before.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    phase: Phase,
    /// The whole `config.toml`, or none when the home had none.
    text: Option<String>,
    /// The one the import wrote, which tells its own changes from those somebody made meanwhile.
    written: String,
    /// The plugins it installs, with their entry in the lock before.
    plugins: BTreeMap<String, Option<Entry>>,
    saved: Vec<recovery::Entry>,
    /// Whether the home itself, or the folder of its settings, did not exist.
    fresh: bool,
    fresh_config: bool,
}

/// The way back from one import, which holds off updates and other imports.
pub(super) struct Undo {
    root: PathBuf,
    record: Record,
    lock: DaemonLock,
}

/// What became of an import that was cut off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Settled {
    Undone,
    Kept,
}

impl Settled {
    pub(crate) fn notice(self) -> &'static str {
        match self {
            Self::Undone => {
                "The last import was cut off, so its changes were undone.\nRestart Krabb when it \
                 runs, and import the Krabbfile again."
            }

            Self::Kept => {
                "The last import was cut off once everything was in place, so it was kept.\n\
                 Restart Krabb when it runs, so it uses the imported settings."
            }
        }
    }
}

impl Undo {
    /// Saves what PLAN is about to change in ROOT, whose configuration is TEXT.
    pub(super) fn begin(root: &Path, text: Option<String>, plan: &Plan) -> Result<Self, Error> {
        // Config may sit apart from the plugins, which are in data.
        let config = krabb_file::Layout::of(root).config().to_path_buf();
        let missing = |folder: &Path| std::fs::symlink_metadata(folder).is_err();
        let (fresh, fresh_config) = (missing(root), missing(&config));

        ensure_real_directory(root)?;

        let lock = lock_at(root, LOCK).map_err(|error| -> Error {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                "An update or another import is running, so nothing was imported.\nTry again \
                 once `krabb status` answers."
                    .into()
            } else {
                error.into()
            }
        })?;

        let mut undo = Self {
            root: root.to_path_buf(),
            lock,
            record: Record {
                phase: Phase::Changing,
                text,
                written: plan.text.clone(),
                plugins: BTreeMap::new(),
                saved: Vec::new(),
                fresh,
                fresh_config,
            },
        };

        match undo.save(&plan.plugins) {
            Ok(()) => Ok(undo),

            Err(error) => {
                if fresh {
                    let _ = recovery::remove(root);
                } else {
                    let _ = undo.discard();
                }

                Err(error)
            }
        }
    }

    fn save(&mut self, plugins: &[PluginChange]) -> Result<(), Error> {
        let lock = load_lock_at(&self.root)?;

        self.record.plugins = plugins
            .iter()
            .map(|plugin| (plugin.id.clone(), lock.plugins.get(&plugin.id).cloned()))
            .collect();

        let paths = plugins
            .iter()
            .map(|plugin| format!("plugins/{}", plugin.id))
            .chain([updates::state::KEPT, FORGOTTEN].map(str::to_owned))
            .collect::<Vec<_>>();

        self.record.saved = recovery::save(&self.root, &folder(&self.root).join("home"), &paths)?;
        self.write()
    }

    /// Records how far the import is. It comes last when an import begins, so a record always
    /// has its copies.
    fn write(&self) -> Result<(), Error> {
        krabb_file::save(folder(&self.root).join(RECORD), serde_json::to_vec(&self.record)?)?;

        Ok(())
    }

    /// Notes that everything is in place, so an import that is cut off from here on stays.
    pub(super) fn placed(&mut self) -> Result<(), Error> {
        self.record.phase = Phase::Placed;
        self.write()
    }

    /// Puts everything back after FAILURE, which the error names when that fails too. The record
    /// then stays, and the next command tries again.
    pub(super) fn restore(mut self, failure: &str) -> Result<(), Error> {
        // Noted first, or a cut here would leave a half undone import that counts as complete.
        if self.record.phase != Phase::Changing {
            self.record.phase = Phase::Changing;
            self.write()?;
        }

        self.put_back().map_err(|error| {
            format!(
                "{}\nWhat the import changed before the failure could not be undone: {}\nTry it \
                 again with `krabb doctor --fix`.",
                sentence(failure.to_owned()),
                sentence(error.to_string())
            )
            .into()
        })
    }

    fn put_back(self) -> Result<(), Error> {
        let Self { root, record, lock } = self;

        let config = krabb_file::Layout::of(&root).config().to_path_buf();
        let destination = crate::home::at(&root, "config.toml");

        // Without its configuration a home counts as never set up, so that file goes first.
        if record.text.is_none() {
            recovery::remove(&destination)?;
        }

        if record.fresh {
            // Windows removes no folder that holds an open file.
            drop(lock);

            if record.fresh_config {
                recovery::remove(&config)?;
            }

            recovery::remove(&root)?;

            return Ok(());
        }

        // Before the plugins, so one that cannot be put back never leaves imported settings on.
        if let Some(text) = &record.text {
            let current = load_config_text(&root)?.unwrap_or_else(|| record.written.clone());

            secure(&destination, carried(text, &record.written, &current))?;
        }

        {
            let _plugins = locks::lock_at_timeout(&root, ".plugins.lock", Duration::from_secs(5))?;

            recovery::restore(&root, &folder(&root).join("home"), &record.saved)?;

            let mut lock = load_lock_at(&root)?;

            for (id, entry) in &record.plugins {
                sweep(&root, id)?;

                match entry {
                    Some(entry) => lock.plugins.insert(id.clone(), entry.clone()),
                    None => lock.plugins.remove(id),
                };
            }

            save_lock_at(&root, &lock)?;
        }

        discard(&root)?;
        drop(lock);

        Ok(())
    }

    /// Ends the way back once the import is complete.
    pub(super) fn discard(self) -> Result<(), Error> {
        discard(&self.root)
    }
}

fn folder(root: &Path) -> PathBuf {
    root.join(FOLDER)
}

/// Removes the record before the copies it needs, so it never promises what is gone.
fn discard(root: &Path) -> Result<(), Error> {
    let folder = folder(root);

    recovery::remove(&folder.join(RECORD))?;
    recovery::remove(&folder)?;

    Ok(())
}

/// Removes what an installation of plugin ID that was cut off left beside it.
fn sweep(root: &Path, id: &str) -> Result<(), Error> {
    let names = ["stage", "check", "backup"].map(|kind| format!(".{id}.{kind}-"));

    for item in std::fs::read_dir(root.join("plugins"))? {
        let item = item?;
        let name = item.file_name();

        if names.iter().any(|start| name.to_string_lossy().starts_with(start)) {
            recovery::remove(&item.path())?;
        }
    }

    Ok(())
}

/// Whether an import was cut off here and still waits to be settled. One that runs is not.
pub(crate) fn pending(root: &Path) -> bool {
    folder(root).join(RECORD).is_file() && !locks::held(root, LOCK).unwrap_or(true)
}

/// Settles an import that was cut off, unless one is running.
pub(crate) fn recover(root: &Path) -> Result<Option<Settled>, Error> {
    let folder = folder(root);

    if std::fs::symlink_metadata(&folder).is_err() {
        return Ok(None);
    }

    let lock = match lock_at(root, LOCK) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(None),
        Err(error) => return Err(error.into()),
    };

    // On a system install root settles what lies in the service account's home.
    for path in [root.join("updates"), folder.clone()] {
        ensure_real_directory(&path)?;
    }

    // Without a record the import was cut off before its first change.
    let Some(bytes) = krabb_file::load(folder.join(RECORD), LIMIT)? else {
        discard(root)?;

        return Ok(None);
    };

    let record = serde_json::from_slice::<Record>(&bytes)
        .ok()
        .filter(|record| record.plugins.keys().all(|id| valid(id)))
        .ok_or("The record of an import that was cut off is unreadable.")?;

    if record.phase == Phase::Placed {
        discard(root)?;

        return Ok(Some(Settled::Kept));
    }

    Undo { root: root.to_path_buf(), record, lock }.put_back()?;

    Ok(Some(Settled::Undone))
}

/// Settles an import that was cut off before a command runs, so no command works on a mix.
pub(crate) fn before_command(root: &Path, json: bool) {
    if !upgrade::settles_updates() {
        return;
    }

    let message = match recover(root) {
        Ok(None) => return,

        Ok(Some(settled)) => {
            info!(?settled, "Settled an import that was cut off.");

            settled.notice().to_owned()
        }

        Err(error) => {
            let error = sentence(error.to_string());

            warn!(error = %diagnostic(&error), "An import that was cut off is not settled.");

            format!(
                "An import was cut off, and its changes could not be undone yet: {error}\nTry it \
                 again with `krabb doctor --fix`."
            )
        }
    };

    if !json {
        eprintln!("{message}");
    }
}

/// BEFORE with what somebody changed since the import wrote WRITTEN, as CURRENT holds it. When
/// the two do not fit together, the import's own way back wins.
fn carried(before: &str, written: &str, current: &str) -> String {
    if written == current {
        return before.to_owned();
    }

    combine(before, written, current).unwrap_or_else(|error| {
        warn!(%error, "Settings changed during the import were not kept.");

        before.to_owned()
    })
}

fn combine(before: &str, written: &str, current: &str) -> Result<String, PluginError> {
    let mut document = before.parse::<DocumentMut>()?;

    crate::config::moves::normalize(document.as_table_mut());

    let (from, to) = (written.parse::<DocumentMut>()?, current.parse::<DocumentMut>()?);
    let (old, new): (Config, Config) = (toml::from_str(written)?, toml::from_str(current)?);

    carry(document.as_table_mut(), from.as_table(), to.as_table());

    let base: Config = toml::from_str(&document.to_string())?;
    let mut rules = base.rules.clone();

    // One saved for a place only the import made has nowhere to apply.
    let came = new
        .rules
        .iter()
        .filter(|rule| !plan::holds(&old.rules, rule) && plan::present(&base, &rule.scope));

    rules.retain(|rule| !plan::holds(&old.rules, rule) || plan::holds(&new.rules, rule));

    for rule in came {
        if !plan::holds(&rules, rule) {
            rules.push(rule.clone());
        }
    }

    if rules != base.rules {
        plan::set_rules(&mut document, &rules)?;
    }

    let text = document.to_string();
    let config: Config = toml::from_str(&text)?;

    config.validate()?;

    Ok(text)
}

/// Makes the changes between FROM and TO in BASE, approvals aside.
fn carry(base: &mut dyn TableLike, from: &dyn TableLike, to: &dyn TableLike) {
    let keys = from
        .iter()
        .chain(to.iter())
        .map(|(key, _)| key.to_owned())
        .filter(|key| key != "rules")
        .collect::<BTreeSet<_>>();

    for key in keys {
        let (old, new) = (from.get(&key), to.get(&key));

        if old.map(plan::plain) == new.map(plan::plain) {
            continue;
        }

        if let (Some(old), Some(new)) =
            (old.and_then(Item::as_table_like), new.and_then(Item::as_table_like))
        {
            // A change inside a section the import made goes with it.
            if let Some(base) = base.get_mut(&key).and_then(Item::as_table_like_mut) {
                carry(base, old, new);
            }

            continue;
        }

        match new {
            Some(new) => plan::replace(base, &key, new.clone()),

            None => {
                base.remove(&key);
            }
        }
    }
}
