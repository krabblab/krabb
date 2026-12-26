//! Undoes an import that failed, and settles one that was cut off by a closed terminal, a crash, or
//! power loss.
//!
//! An import saves what it is about to change, then a record of it, before the first change. An
//! import that was cut off leaves the record. Other commands only name it, since undoing hours
//! later could put something older over what somebody did since. The next import and `krabb doctor
//! --fix` settle it, and both leave alone what changed since. The lock is the one updates hold, so
//! neither starts while the other works.

use super::plan;
use super::*;

use krabb_migrations::recovery;
use toml_edit::{DocumentMut, Item, TableLike};

/// Below the updates folder, which backups and moves already leave out.
const FOLDER: &str = "updates/import";
const RECORD: &str = "record.json";
const LOCK: &str = ".update.lock";
const LIMIT: u64 = 8 * 1024 * 1024;
/// Where settings are kept that somebody changed since, when undoing an import cannot keep them.
const SETTINGS: &str = "updates/import-settings";

type Error = Box<dyn std::error::Error + Send + Sync>;

/// How far an import got.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// The home may be a mix of before and after, so it goes back.
    Changing,
    /// Settings and plugins fit together, but a running Krabb may still go by earlier ones.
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
    /// The plugins it installs.
    plugins: BTreeMap<String, Replaced>,
    saved: Vec<recovery::Entry>,
    /// The approvals it made the home forget, which it did not remember before.
    forgot: Vec<String>,
    /// Whether the home itself, or the folder of its settings, did not exist.
    fresh: bool,
    fresh_config: bool,
    /// Whether Krabb already had to restart for an earlier import that was cut off.
    owed: bool,
    /// What an undo that failed halfway already dropped, and where it is.
    dropped: Vec<String>,
    kept: Option<PathBuf>,
}

impl Record {
    /// Keeps CURRENT, the settings of ROOT, before DROPPED goes from them. It is noted first, so
    /// the next try still names it when this one fails.
    fn part_with(&mut self, root: &Path, current: &str, dropped: Vec<String>) -> Result<(), Error> {
        if dropped.is_empty() {
            return Ok(());
        }

        self.kept = Some(keep(root, current)?);
        self.dropped.extend(dropped);

        self.write(root)
    }

    fn write(&self, root: &Path) -> Result<(), Error> {
        krabb_file::save(folder(root).join(RECORD), serde_json::to_vec(self)?)?;

        Ok(())
    }
}

/// A plugin the import installs, and what was there before.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Replaced {
    entry: Option<Entry>,
    /// The schema of the data that an uninstalled plugin left here.
    state: Option<updates::state::State>,
    target: KrabbPlugin,
}

impl Replaced {
    /// Whether the plugin is still as the import found or left it, by its entry NOW in the lock.
    fn untouched(&self, now: Option<&Entry>) -> bool {
        let Some(now) = now else {
            return self.entry.is_none();
        };

        let imported = now.version == self.target.version
            && plan::same_source(now, &self.target)
            && plan::same_revision(now, &self.target);

        imported
            || self.entry.as_ref().is_some_and(|entry| {
                serde_json::to_value(entry).ok() == serde_json::to_value(now).ok()
            })
    }
}

/// The way back from one import, which holds off updates and other imports.
pub(super) struct Undo {
    root: PathBuf,
    record: Record,
    lock: DaemonLock,
}

/// What became of an import that was cut off.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub(crate) enum Settled {
    /// Everything is as before it, except for LEFT, which changed since. What was DROPPED changed
    /// since as well, but goes with what the import had made, and is still in the file SAVED.
    Undone { left: Vec<String>, dropped: Vec<String>, saved: Option<PathBuf> },
    /// Everything was in place already.
    Kept,
    /// Its record was unreadable, so nothing was undone, and its copies are now in SAVED.
    SetAside { saved: PathBuf },
}

impl Settled {
    /// What somebody changed since and is gone now, as more lines of a message, or nothing.
    pub(super) fn lost(&self) -> String {
        match self {
            Self::Undone { dropped, saved: Some(saved), .. } => format!(
                "\nThese changed since, and only fit the import: {}.\nThe settings with them are \
                 in {}.",
                dropped.join(", "),
                saved.display()
            ),

            _ => String::new(),
        }
    }

    pub(crate) fn notice(&self) -> String {
        match self {
            Self::Undone { left, .. } => {
                let except = if left.is_empty() {
                    String::new()
                } else {
                    format!(", except for what changed since: {}", left.join(", "))
                };

                format!(
                    "The last import was cut off, so its changes were undone{except}.{}",
                    self.lost()
                )
            }

            Self::Kept => {
                "The last import was cut off once everything was in place, so it was kept.".into()
            }

            Self::SetAside { saved } => format!(
                "The last import was cut off, and its record is unreadable, so nothing was \
                 undone.\nWhat it had saved is in {}.\nImport the Krabbfile again, or check the \
                 settings and plugins yourself.",
                saved.display()
            ),
        }
    }
}

/// What an import that was cut off still needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pending {
    Settling,
    Restart,
}

impl Pending {
    /// How `--json` names it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Settling => "unfinished",
            Self::Restart => "restart",
        }
    }
}

impl Undo {
    /// Saves what importing FILE by PLAN is about to change in ROOT, whose configuration is TEXT.
    pub(super) fn begin(
        root: &Path,
        text: Option<String>,
        file: &Krabbfile,
        plan: &Plan,
    ) -> Result<Self, Error> {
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

        // Its record stays until the new one replaces it, so a restart it needs is never lost.
        let owed = owed(root)?;

        let mut undo = Self {
            root: root.to_path_buf(),
            lock,
            record: Record {
                phase: Phase::Changing,
                text,
                written: plan.text.clone(),
                plugins: BTreeMap::new(),
                saved: Vec::new(),
                forgot: Vec::new(),
                fresh,
                fresh_config,
                owed,
                dropped: Vec::new(),
                kept: None,
            },
        };

        match undo.save(file, plan) {
            Ok(()) => Ok(undo),

            Err(error) => {
                let _ = undo.abandon();

                // Somebody else may have set it up since this looked.
                let _ = clear(root, fresh, fresh_config);

                Err(error)
            }
        }
    }

    fn save(&mut self, file: &Krabbfile, plan: &Plan) -> Result<(), Error> {
        let lock = load_lock_at(&self.root)?;
        let changes = |plugin: &&KrabbPlugin| plan.plugins.iter().any(|item| item.id == plugin.id);

        for target in file.plugins.iter().filter(changes) {
            let id = target.id.clone();

            let replaced = Replaced {
                entry: lock.plugins.get(&id).cloned(),
                state: updates::state::kept_for(&self.root, &id)?,
                target: target.clone(),
            };

            self.record.plugins.insert(id, replaced);
        }

        let paths =
            self.record.plugins.keys().map(|id| format!("plugins/{id}")).collect::<Vec<_>>();

        self.record.saved = recovery::save(&self.root, &folder(&self.root).join("home"), &paths)?;

        // Only what somebody removes from now on stays away after an undo.
        forgotten::in_force(&self.root, &load_config_at(&self.root)?.rules)?;

        self.record.forgot = forgotten::unknown(&self.root, &plan.forgotten)?;
        self.write()
    }

    /// Remembers RULES as forgotten, noted first so undoing the import takes that back.
    pub(super) fn forget(&mut self, rules: &[Rule]) -> Result<(), Error> {
        let new = forgotten::unknown(&self.root, rules)?;

        if !new.is_empty() {
            self.record.forgot.extend(new);
            self.write()?;
        }

        forgotten::remember(&self.root, rules)
    }

    /// Records how far the import is. It comes last when an import begins, so a record always
    /// has its copies.
    fn write(&self) -> Result<(), Error> {
        self.record.write(&self.root)
    }

    /// Notes that everything is in place, so an import that is cut off from here on stays.
    pub(super) fn placed(&mut self) -> Result<(), Error> {
        self.record.phase = Phase::Placed;
        self.write()
    }

    /// Puts everything back after FAILURE, which the error names when that fails too. The record
    /// then stays for `krabb doctor --fix`.
    pub(super) fn restore(mut self, failure: &str) -> Result<Settled, Error> {
        // Noted first, or a cut here would leave a half undone import that counts as complete.
        if self.record.phase != Phase::Changing {
            self.record.phase = Phase::Changing;
            self.write()?;
        }

        self.put_back(true).map_err(|error| {
            format!(
                "{}\nWhat the import changed before the failure could not be undone: {}\nTry it \
                 again with `krabb doctor --fix`.",
                sentence(failure.to_owned()),
                sentence(error.to_string())
            )
            .into()
        })
    }

    /// Puts everything back, and names what it left alone because it changed since. ALL leaves
    /// nothing alone, since an import that fails knows that the changes are its own.
    fn put_back(self, all: bool) -> Result<Settled, Error> {
        let Self { root, mut record, lock } = self;

        let destination = crate::home::at(&root, "config.toml");
        let current = load_config_text(&root)?;
        let removed = forgotten::by_people(&root)?;
        let mut left = Vec::new();

        // Before the plugins, so one that cannot be put back never leaves imported settings on.
        match (&record.text, current) {
            (Some(text), current) => {
                let current = current.unwrap_or_else(|| record.written.clone());
                let carried = carried(text, &record.written, &current, &removed);

                record.part_with(&root, &current, carried.dropped)?;
                secure(&destination, carried.text)?;
            }

            (None, Some(current)) if !all && current != record.written => {
                left.push("config.toml".to_owned());
            }

            (None, current) => {
                if let Some(current) = current.filter(|current| *current != record.written) {
                    record.part_with(&root, &current, vec!["config.toml".to_owned()])?;
                }

                recovery::remove(&destination)?;
            }
        }

        {
            let _plugins = locks::lock_at_timeout(&root, ".plugins.lock", Duration::from_secs(5))?;
            let mut lock = load_lock_at(&root)?;

            for (id, replaced) in &record.plugins {
                if !all && !replaced.untouched(lock.plugins.get(id)) {
                    left.push(format!("plugin {id}"));

                    continue;
                }

                let path = format!("plugins/{id}");
                let saved = record
                    .saved
                    .iter()
                    .filter(|saved| saved.path == path)
                    .cloned()
                    .collect::<Vec<_>>();

                recovery::restore(&root, &folder(&root).join("home"), &saved)?;
                sweep(&root, id)?;
                updates::state::keep(&root, id, replaced.state.as_ref())?;

                match &replaced.entry {
                    Some(entry) => lock.plugins.insert(id.clone(), entry.clone()),
                    None => lock.plugins.remove(id),
                };
            }

            save_lock_at(&root, &lock)?;
        }

        forgotten::take_back(&root, &record.forgot)?;
        abandon(&root, record.owed)?;
        drop(lock);

        if record.text.is_none() && left.is_empty() {
            clear(&root, record.fresh, record.fresh_config)?;
        }

        Ok(Settled::Undone { left, dropped: record.dropped, saved: record.kept })
    }

    /// Ends the way back once the import is complete and Krabb uses it.
    pub(super) fn discard(self) -> Result<(), Error> {
        discard(&self.root)
    }

    /// Ends the way back before the first change.
    pub(super) fn abandon(self) -> Result<(), Error> {
        abandon(&self.root, self.record.owed)
    }
}

fn folder(root: &Path) -> PathBuf {
    root.join(FOLDER)
}

/// Whether Krabb still has to restart for an import that was cut off.
///
/// # Errors
///
/// Fails when one still has to be settled, since its record is the only way back from it.
fn owed(root: &Path) -> Result<bool, Error> {
    let bytes = match krabb_file::load(folder(root).join(RECORD), LIMIT) {
        Ok(None) => return Ok(false),
        Ok(Some(bytes)) => bytes,
        Err(_) => Vec::new(),
    };

    if read(&bytes).is_some_and(|record| record.phase == Phase::Placed) {
        return Ok(true);
    }

    Err("Another import was cut off meanwhile, so nothing was imported.\nRun this one again, \
         which first settles the other."
        .into())
}

/// Keeps TEXT, the settings of ROOT, beside the record, under the first name that is free.
fn keep(root: &Path, text: &str) -> Result<PathBuf, Error> {
    let path = free(root, SETTINGS, ".toml")?;

    secure(&path, text)?;

    Ok(path)
}

/// Removes the record before the copies it needs, so it never promises what is gone.
fn discard(root: &Path) -> Result<(), Error> {
    let folder = folder(root);

    recovery::remove(&folder.join(RECORD))?;
    recovery::remove(&folder)?;

    Ok(())
}

/// Ends a way back, and notes when Krabb still has to restart, which is OWED.
fn abandon(root: &Path, owed: bool) -> Result<(), Error> {
    if !owed {
        return discard(root);
    }

    let record = Record {
        phase: Phase::Placed,
        text: None,
        written: String::new(),
        plugins: BTreeMap::new(),
        saved: Vec::new(),
        forgot: Vec::new(),
        fresh: false,
        fresh_config: false,
        owed,
        dropped: Vec::new(),
        kept: None,
    };

    record.write(root)?;
    recovery::remove(&folder(root).join("home"))?;

    Ok(())
}

/// Removes the home an import created, HOME, and the folder of its settings, CONFIG, unless they
/// hold anything besides what setting up a home leaves there.
fn clear(root: &Path, home: bool, config: bool) -> Result<(), Error> {
    let settings = krabb_file::Layout::of(root).config().to_path_buf();

    if config && settings != root && only_scaffold(root, &settings)? {
        recovery::remove(&settings)?;
    }

    if home && only_scaffold(root, root)? {
        recovery::remove(root)?;
    }

    Ok(())
}

/// Whether FOLDER, in the home ROOT, holds only locks, logs, an empty list of plugins, and
/// instructions nobody edited.
fn only_scaffold(root: &Path, folder: &Path) -> Result<bool, Error> {
    let logs = crate::home::at(root, "logs");
    let system = root.join("data/system");
    let mut folders = vec![folder.to_path_buf()];

    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(&folder)? {
            let item = item?;
            let (path, name) = (item.path(), item.file_name());
            let name = name.to_string_lossy();

            if item.file_type()?.is_dir() {
                if path != logs {
                    folders.push(path);
                }

                continue;
            }

            let holds =
                |text: &str| std::fs::read(&path).is_ok_and(|bytes| bytes == text.as_bytes());

            let scaffold = name.starts_with('.') && name.ends_with(".lock")
                || path == crate::home::at(root, "plugins.lock")
                    && load_lock_at(root)?.plugins.is_empty()
                || path == system.join("KRAB.md") && holds(templates::KRAB)
                || path == system.join("KLAW.md") && holds(templates::KLAW);

            if !scaffold {
                return Ok(false);
            }
        }
    }

    Ok(true)
}

/// Removes what an installation of plugin ID that was cut off left beside it.
fn sweep(root: &Path, id: &str) -> Result<(), Error> {
    let names = ["stage", "check", "backup"].map(|kind| format!(".{id}.{kind}-"));

    let items = match std::fs::read_dir(root.join("plugins")) {
        Ok(items) => items,
        // The import was cut off before it installed anything.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };

    for item in items {
        let item = item?;
        let name = item.file_name();

        if names.iter().any(|start| name.to_string_lossy().starts_with(start)) {
            recovery::remove(&item.path())?;
        }
    }

    Ok(())
}

fn read(bytes: &[u8]) -> Option<Record> {
    serde_json::from_slice::<Record>(bytes)
        .ok()
        .filter(|record| record.plugins.keys().all(|id| valid(id)))
}

/// What an import that was cut off here still needs. One that runs needs nothing.
pub(crate) fn pending(root: &Path) -> Option<Pending> {
    let bytes = match krabb_file::load(folder(root).join(RECORD), LIMIT) {
        Ok(None) => return None,
        Ok(Some(bytes)) => bytes,
        Err(_) => Vec::new(),
    };

    if locks::held(root, LOCK).unwrap_or(true) {
        return None;
    }

    match read(&bytes) {
        Some(record) if record.phase == Phase::Placed => Some(Pending::Restart),
        _ => Some(Pending::Settling),
    }
}

/// Settles an import that was cut off, unless one is running. When Krabb is RUNNING, a note stays
/// that it has to restart, which `restarted` removes.
pub(crate) fn recover(root: &Path, running: bool) -> Result<Option<Settled>, Error> {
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

    let bytes = match krabb_file::load(folder.join(RECORD), LIMIT) {
        // Without a record the import was cut off before its first change.
        Ok(None) => {
            discard(root)?;

            return Ok(None);
        }

        Ok(Some(bytes)) => bytes,

        // One that is too large or no file is as unreadable as a damaged one.
        Err(_) => Vec::new(),
    };

    let Some(mut record) = read(&bytes) else {
        let saved = aside(root, &folder)?;

        abandon(root, running)?;

        return Ok(Some(Settled::SetAside { saved }));
    };

    if record.phase == Phase::Placed {
        if !running {
            discard(root)?;
        }

        return Ok(Some(Settled::Kept));
    }

    record.owed = running;

    Undo { root: root.to_path_buf(), record, lock }.put_back(false).map(Some)
}

/// Moves FOLDER beside itself, under the first name that is free.
fn aside(root: &Path, folder: &Path) -> Result<PathBuf, Error> {
    let free = free(root, &format!("{FOLDER}-unreadable"), "")?;

    std::fs::rename(folder, &free)?;

    Ok(free)
}

/// The first path below ROOT that is free, from START, a number, and END.
fn free(root: &Path, start: &str, end: &str) -> Result<PathBuf, Error> {
    (1..1000)
        .map(|number| root.join(format!("{start}-{number}{end}")))
        .find(|path| std::fs::symlink_metadata(path).is_err())
        .ok_or_else(|| "Too many files of earlier imports lie in the updates folder.".into())
}

/// Notes that Krabb now uses the settings and plugins of ROOT, unless an import is running or
/// still has to be settled.
pub(crate) fn restarted(root: &Path) -> Result<(), Error> {
    if pending(root) != Some(Pending::Restart) {
        return Ok(());
    }

    let _lock = lock_at(root, LOCK)?;

    // Another import may have begun in between.
    if krabb_file::load(folder(root).join(RECORD), LIMIT)?
        .and_then(|bytes| read(&bytes))
        .is_some_and(|record| record.phase == Phase::Placed)
    {
        discard(root)?;
    }

    Ok(())
}

/// Names an import that was cut off before a command runs, which changes nothing.
pub(crate) fn before_command(root: &Path, json: bool) {
    let Some(pending) = pending(root) else {
        return;
    };

    warn!(pending = pending.name(), "An import was cut off.");

    if json {
        return;
    }

    eprintln!(
        "{}",
        match pending {
            Pending::Settling => {
                "An import was cut off, so settings and plugins may not fit together.\nImport the \
                 Krabbfile again, or undo it with `krabb doctor --fix`."
            }

            Pending::Restart => {
                "An import was cut off before Krabb restarted.\nRestart Krabb if it runs, such as \
                 with `krabb service restart`."
            }
        }
    );
}

/// Settings from before an import, with what somebody changed since.
struct Carried {
    text: String,
    /// What they could not take along.
    dropped: Vec<String>,
}

/// BEFORE with what somebody changed since the import wrote WRITTEN, as CURRENT holds it. When
/// the two do not fit together, the import's own way back wins. The approvals in REMOVED stay away,
/// even when somebody allowed one again before removing it.
fn carried(before: &str, written: &str, current: &str, removed: &[Rule]) -> Carried {
    if written == current && removed.is_empty() {
        return Carried { text: before.to_owned(), dropped: Vec::new() };
    }

    combine(before, written, current, removed).unwrap_or_else(|error| {
        warn!(%error, "Settings changed during the import were not kept.");

        // Nobody can tell which approvals somebody removed since, and Krabb asks for one again.
        let text = before.parse::<DocumentMut>().map_or_else(
            |_| before.to_owned(),
            |mut document| {
                document.remove("rules");
                document.to_string()
            },
        );

        Carried { text, dropped: vec!["config.toml".to_owned()] }
    })
}

fn combine(
    before: &str,
    written: &str,
    current: &str,
    removed: &[Rule],
) -> Result<Carried, PluginError> {
    let mut document = before.parse::<DocumentMut>()?;

    crate::config::moves::normalize(document.as_table_mut());

    let (from, to) = (written.parse::<DocumentMut>()?, current.parse::<DocumentMut>()?);
    let (old, new): (Config, Config) = (toml::from_str(written)?, toml::from_str(current)?);

    let mut dropped = Vec::new();

    carry(document.as_table_mut(), from.as_table(), to.as_table(), "", &mut dropped);

    let base: Config = toml::from_str(&document.to_string())?;
    let mut rules = base.rules.clone();

    rules.retain(|rule| {
        let stays = !plan::holds(&old.rules, rule) || plan::holds(&new.rules, rule);

        stays && !plan::holds(removed, rule)
    });

    for rule in new.rules.iter().filter(|rule| !plan::holds(&old.rules, rule)) {
        // One saved for a place only the import made has nowhere to apply.
        if !plan::present(&base, &rule.scope) {
            dropped.push(format!("the approval {} {}", rule.scope, plan::allowed(rule)));
        } else if !plan::holds(&rules, rule) {
            rules.push(rule.clone());
        }
    }

    if rules != base.rules {
        plan::set_rules(&mut document, &rules)?;
    }

    let text = document.to_string();
    let config: Config = toml::from_str(&text)?;

    config.validate()?;

    Ok(Carried { text, dropped })
}

/// Makes the changes between FROM and TO in BASE, approvals aside. They are at PATH in the
/// settings, and those inside a section that only the import made are added to DROPPED.
fn carry(
    base: &mut dyn TableLike,
    from: &dyn TableLike,
    to: &dyn TableLike,
    path: &str,
    dropped: &mut Vec<String>,
) {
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

        let nothing = toml_edit::Table::new();
        let path = format!("{path}{key}.");
        let before = base.get_mut(&key).and_then(Item::as_table_like_mut);

        let from: Option<&dyn TableLike> = match old {
            Some(old) => old.as_table_like(),
            // Adding to a section that the import took away keeps the rest of it, such as what
            // limits a channel.
            None => before.is_some().then_some(&nothing as &dyn TableLike),
        };

        if let (Some(from), Some(to)) = (from, new.and_then(Item::as_table_like)) {
            match before {
                Some(before) => carry(before, from, to, &path, dropped),
                None => dropped.extend(changed(from, to, &path)),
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

/// The settings that differ between OLD and NEW, which are at PATH.
fn changed(old: &dyn TableLike, new: &dyn TableLike, path: &str) -> Vec<String> {
    let keys = old.iter().chain(new.iter()).map(|(key, _)| key).collect::<BTreeSet<_>>();

    keys.into_iter()
        .filter(|key| old.get(key).map(plan::plain) != new.get(key).map(plan::plain))
        .map(|key| format!("{path}{key}"))
        .collect()
}
