use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static SYSTEM: AtomicBool = AtomicBool::new(false);

/// Makes this process use the system-wide home, as a system service and its administrator do.
pub fn use_system() {
    SYSTEM.store(true, Ordering::Relaxed);
}

static NO_FILE_LOGS: AtomicBool = AtomicBool::new(false);

/// Keeps this process's log out of the log folder, as for an administrator's commands on a
/// system home, whose files the service account could not write after them.
pub fn skip_file_logs() {
    NO_FILE_LOGS.store(true, Ordering::Relaxed);
}

/// Whether this process may write its log to the log folder.
pub fn file_logs() -> bool {
    !NO_FILE_LOGS.load(Ordering::Relaxed)
}

/// Whether this process uses the system-wide home: after [`use_system`], or with
/// `KRABB_SYSTEM=1`, which the system service sets.
pub fn system() -> bool {
    SYSTEM.load(Ordering::Relaxed)
        || std::env::var_os("KRABB_SYSTEM").is_some_and(|value| value == "1")
}

/// Keep existing state usable until an offline migration moves it to the current layout.
pub fn location(root: &Path, relative: &str, legacy: &str) -> PathBuf {
    existing(root.join(relative), root.join(legacy))
}

/// CURRENT, unless only PREVIOUS is there, as a file an older Krabb left behind.
pub fn existing(current: PathBuf, previous: PathBuf) -> PathBuf {
    if std::fs::symlink_metadata(&current).is_err() && std::fs::symlink_metadata(&previous).is_ok()
    {
        previous
    } else {
        current
    }
}

/// One kind of Krabb file, each with its own folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `config.toml` and `plugins.lock`.
    Config,
    /// Sessions, memory, credentials, plugins, the workspace, and everything else kept.
    Data,
    /// Logs.
    State,
    /// Files Krabb can download or build again.
    Cache,
    /// Locks and the daemon's address and token, which last only while it runs.
    Runtime,
}

impl Kind {
    pub const ALL: [Self; 5] = [Self::Config, Self::Data, Self::State, Self::Cache, Self::Runtime];

    /// The variable that moves this kind on its own.
    pub fn variable(self) -> &'static str {
        match self {
            Self::Config => "KRABB_CONFIG_DIR",
            Self::Data => "KRABB_DATA_DIR",
            Self::State => "KRABB_STATE_DIR",
            Self::Cache => "KRABB_CACHE_DIR",
            Self::Runtime => "KRABB_RUNTIME_DIR",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Data => "data",
            Self::State => "state",
            Self::Cache => "cache",
            Self::Runtime => "runtime",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What decided where one kind lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Its own `KRABB_<KIND>_DIR` variable.
    Variable,
    /// `KRABB_HOME`, which keeps every kind in one folder.
    Home,
    /// A home from before the OS layout, which keeps working in one folder until migrated.
    Legacy,
    /// The OS standard location.
    Standard,
    /// The OS standard location for a system-wide install.
    System,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Variable => "variable",
            Self::Home => "KRABB_HOME",
            Self::Legacy => "legacy home",
            Self::Standard => "OS standard",
            Self::System => "system",
        }
    }
}

/// The operating systems whose conventions Krabb follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

/// Where each kind of Krabb file lives, and what decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    paths: [PathBuf; 5],
    origins: [Origin; 5],
}

impl Layout {
    /// Every kind in ROOT, as a Krabb home has always been arranged.
    pub fn single(root: &Path, origin: Origin) -> Self {
        let paths = [
            root.to_path_buf(),
            root.to_path_buf(),
            root.to_path_buf(),
            root.join("cache"),
            root.join("run"),
        ];

        Self { paths, origins: [origin; 5] }
    }

    /// The layout this process uses, from its environment and the files already there.
    pub fn current() -> Self {
        if system() {
            return Self::resolve_system(Os::current(), |name| std::env::var_os(name));
        }

        Self::resolve(Os::current(), |name| std::env::var_os(name), Path::exists)
    }

    /// The system-wide layout on OS, where `KRABB_<KIND>_DIR` and `KRABB_HOME` still win.
    pub fn resolve_system(os: Os, env: impl Fn(&str) -> Option<OsString>) -> Self {
        let read = |name: &str| env(name).filter(|value| !value.is_empty()).map(PathBuf::from);

        let mut layout = match read("KRABB_HOME") {
            Some(home) => Self::single(&home, Origin::Home),
            None => Self::system_standard(os, &read),
        };

        layout.apply_variables(&read);
        layout
    }

    /// The OS folders for a system-wide install, run by its own service account.
    pub fn system_standard(os: Os, read: &impl Fn(&str) -> Option<PathBuf>) -> Self {
        let paths = match os {
            Os::Linux => [
                PathBuf::from("/etc/krabb"),
                PathBuf::from("/var/lib/krabb"),
                PathBuf::from("/var/log/krabb"),
                PathBuf::from("/var/cache/krabb"),
                PathBuf::from("/run/krabb"),
            ],

            Os::Macos => {
                let support = PathBuf::from("/Library/Application Support/Krabb");

                [
                    support.clone(),
                    support.clone(),
                    PathBuf::from("/Library/Logs/Krabb"),
                    PathBuf::from("/Library/Caches/Krabb"),
                    support.join("run"),
                ]
            }

            Os::Windows => {
                let data = read("ProgramData")
                    .or_else(|| read("PROGRAMDATA"))
                    .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"))
                    .join("Krabb");

                [data.clone(), data.clone(), data.clone(), data.join("cache"), data.join("run")]
            }
        };

        Self { paths, origins: [Origin::System; 5] }
    }

    /// The folders a home from before this layout moves to, from this process's variables.
    pub fn target() -> Self {
        // Reporting every path as present rules out the older home, and `KRABB_HOME` there
        // still names the folder being moved, not the one it moves to.
        let env = |name: &str| (name != "KRABB_HOME").then(|| std::env::var_os(name)).flatten();

        Self::resolve(Os::current(), env, |_| true)
    }

    /// The layout of the home whose data folder is ROOT.
    ///
    /// A root other than this process's own, such as one a test or a command names, keeps
    /// every kind in that one folder.
    pub fn of(root: &Path) -> Self {
        let current = Self::current();

        if current.data() == root { current } else { Self::single(root, Origin::Home) }
    }

    /// The layout on OS from the variables ENV reads, where EXISTS tells whether a path is
    /// there.
    ///
    /// Each `KRABB_<KIND>_DIR` wins for its kind; then `KRABB_HOME` keeps every kind in one
    /// folder; then a home from before this layout keeps working where it is until it is
    /// migrated; then the OS standard applies.
    pub fn resolve(
        os: Os,
        env: impl Fn(&str) -> Option<OsString>,
        exists: impl Fn(&Path) -> bool,
    ) -> Self {
        let read = |name: &str| env(name).filter(|value| !value.is_empty()).map(PathBuf::from);

        // A home moved into the OS folders leaves a marker in its old folder, so a `KRABB_HOME`
        // still naming that folder, as services and updates from before the move do, finds
        // the home where it went.
        let home = read("KRABB_HOME").filter(|home| !forwards(home, &exists));

        let mut layout = if let Some(home) = home {
            Self::single(&home, Origin::Home)
        } else {
            let standard = Self::standard(os, &read);

            let older = older_home(&read, &exists, standard.data());

            match older {
                Some(legacy) => Self::single(&legacy, Origin::Legacy),
                None => standard,
            }
        };

        layout.apply_variables(&read);
        layout
    }

    fn apply_variables(&mut self, read: &impl Fn(&str) -> Option<PathBuf>) {
        for kind in Kind::ALL {
            if let Some(path) = read(kind.variable()) {
                self.paths[kind.index()] = path;
                self.origins[kind.index()] = Origin::Variable;
            }
        }
    }

    /// The OS standard folders, ignoring `KRABB_HOME`, overrides, and older homes.
    pub fn standard(os: Os, read: &impl Fn(&str) -> Option<PathBuf>) -> Self {
        let home = user_home(read);

        // The XDG specification says relative values are invalid and must be ignored.
        let xdg = |name: &str, fallback: &str| {
            read(name).filter(|path| path.is_absolute()).unwrap_or_else(|| home.join(fallback))
        };

        let paths = match os {
            Os::Linux => {
                let state = xdg("XDG_STATE_HOME", ".local/state").join("krabb");

                // The daemon's lock lives here, so it must not depend on `XDG_RUNTIME_DIR`,
                // which ssh, cron, and `sudo -u` shells lack while the service has it: two
                // folders would let two daemons own one home.
                let runtime = state.join("run");

                [
                    xdg("XDG_CONFIG_HOME", ".config").join("krabb"),
                    xdg("XDG_DATA_HOME", ".local/share").join("krabb"),
                    state,
                    xdg("XDG_CACHE_HOME", ".cache").join("krabb"),
                    runtime,
                ]
            }

            Os::Macos => {
                let library = home.join("Library");
                let support = library.join("Application Support").join("Krabb");

                // `$TMPDIR` differs between a login shell and a launchd job, and macOS deletes
                // old files there, so the daemon's lock and address stay with data.
                let runtime = support.join("run");

                [
                    support.clone(),
                    support,
                    library.join("Logs").join("Krabb"),
                    library.join("Caches").join("Krabb"),
                    runtime,
                ]
            }

            Os::Windows => {
                let roaming = read("APPDATA").unwrap_or_else(|| home.join("AppData\\Roaming"));
                let local = read("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData\\Local"));
                let data = local.join("Krabb");

                [
                    roaming.join("Krabb"),
                    data.clone(),
                    data.clone(),
                    data.join("cache"),
                    data.join("run"),
                ]
            }
        };

        Self { paths, origins: [Origin::Standard; 5] }
    }

    pub fn path(&self, kind: Kind) -> &Path {
        &self.paths[kind.index()]
    }

    pub fn origin(&self, kind: Kind) -> Origin {
        self.origins[kind.index()]
    }

    pub fn config(&self) -> &Path {
        self.path(Kind::Config)
    }

    pub fn data(&self) -> &Path {
        self.path(Kind::Data)
    }

    pub fn state(&self) -> &Path {
        self.path(Kind::State)
    }

    pub fn cache(&self) -> &Path {
        self.path(Kind::Cache)
    }

    pub fn runtime(&self) -> &Path {
        self.path(Kind::Runtime)
    }

    /// Where RELATIVE, a path as a one-folder home names it, lives in this layout.
    ///
    /// Recovery points, migrations, and older code name paths that way, so this one mapping
    /// keeps them all in step: `config.toml`, `plugins.lock`, and the lock that guards them
    /// go to config, `logs` to state, `cache` and `run` to their own folders, and the rest
    /// to data.
    pub fn locate(&self, relative: impl AsRef<Path>) -> PathBuf {
        let relative = relative.as_ref();
        let mut parts = relative.components();
        let first = parts.next().and_then(|part| part.as_os_str().to_str());

        match first {
            Some("config.toml" | "plugins.lock" | ".metadata.lock") => self.config().join(relative),
            Some("logs") => self.state().join(relative),
            Some("cache") => self.cache().join(parts.as_path()),
            Some("run") => self.runtime().join(parts.as_path()),
            _ => self.data().join(relative),
        }
    }

    /// Whether every kind shares one folder, as `KRABB_HOME` and older homes keep them.
    pub fn is_single(&self) -> bool {
        Kind::ALL.iter().all(|kind| matches!(self.origin(*kind), Origin::Home | Origin::Legacy))
    }

    /// The variables that give a child process this exact layout.
    pub fn variables(&self) -> Vec<(&'static str, &Path)> {
        Kind::ALL.iter().map(|kind| (kind.variable(), self.path(*kind))).collect()
    }
}

/// The marker a moved home leaves in its old folder, naming where it went.
pub const MOVED: &str = "moved.json";

/// Beside the marker once nothing can take the home back to its old folder: a move made by
/// hand, or one whose old folder was deleted.
pub const SETTLED: &str = "moved.settled";

/// The recovery point an update keeps in the old folder while the home it moved can still go
/// back; a Krabb from before the move that rolls back removes it.
const KEPT_POINT: &str = "updates/recovery/point.json";

/// Whether the old folder FOLDER sends `KRABB_HOME` on to where its home moved.
///
/// A rollback by a Krabb from before the move puts the old folder back without knowing the
/// marker, but removes the recovery point, so forwarding ends there too.
pub fn forwards(folder: &Path, exists: &impl Fn(&Path) -> bool) -> bool {
    exists(&folder.join(MOVED))
        && (exists(&folder.join(SETTLED)) || exists(&folder.join(KEPT_POINT)))
}

/// The home from before 0.1.0-rc.7 that has not moved yet, kept as one folder until a move
/// takes it into the OS folders.
///
/// An older home always has its `data` folder; config alone is what a finished move leaves in
/// `~/.config/krabb` on Linux, which is the new config folder.
fn older_home(
    read: &impl Fn(&str) -> Option<PathBuf>,
    exists: &impl Fn(&Path) -> bool,
    data: &Path,
) -> Option<PathBuf> {
    let legacy = legacy_root(read);
    let older = exists(&legacy.join("config.toml")) && exists(&legacy.join("data"));

    // A copy whose old folder stopped forwarding was rolled back, so the old folder is the home.
    let stale = exists(&legacy.join(MOVED)) && !forwards(&legacy, exists);

    (older && (!exists(data) || stale)).then_some(legacy)
}

/// Where Krabb kept every kind before this layout, and still does until a home is migrated.
pub fn legacy_root(read: &impl Fn(&str) -> Option<PathBuf>) -> PathBuf {
    read("XDG_CONFIG_HOME")
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| user_home(read).join(".config"))
        .join("krabb")
}

fn user_home(read: &impl Fn(&str) -> Option<PathBuf>) -> PathBuf {
    read("HOME").or_else(|| read("USERPROFILE")).unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;

    #[test]
    fn prefers_current_state_and_preserves_existing_legacy_state() {
        let root = std::env::temp_dir().join(format!("krabb-layout-{}", std::process::id()));

        std::fs::create_dir_all(&root).unwrap();

        let current = root.join("new");

        assert_eq!(location(&root, "new", "old"), current);

        std::fs::write(root.join("old"), "legacy").unwrap();

        assert_eq!(location(&root, "new", "old"), root.join("old"));

        std::fs::write(&current, "current").unwrap();

        assert_eq!(location(&root, "new", "old"), current);

        std::fs::remove_dir_all(root).unwrap();
    }

    fn resolve(os: Os, variables: &[(&str, &str)], present: &[&str]) -> Layout {
        let variables: BTreeMap<String, OsString> =
            variables.iter().map(|(name, value)| ((*name).into(), (*value).into())).collect();

        Layout::resolve(
            os,
            |name| variables.get(name).cloned(),
            |path| present.iter().any(|item| Path::new(item) == path),
        )
    }

    fn paths(layout: &Layout) -> Vec<String> {
        // Windows joins with backslashes, so expectations use one separator everywhere.
        Kind::ALL
            .iter()
            .map(|kind| layout.path(*kind).display().to_string().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn linux_follows_xdg_and_its_defaults() {
        let defaults = resolve(Os::Linux, &[("HOME", "/home/a")], &[]);

        assert_eq!(
            paths(&defaults),
            [
                "/home/a/.config/krabb",
                "/home/a/.local/share/krabb",
                "/home/a/.local/state/krabb",
                "/home/a/.cache/krabb",
                "/home/a/.local/state/krabb/run",
            ]
        );

        assert!(Kind::ALL.iter().all(|kind| defaults.origin(*kind) == Origin::Standard));
        assert!(!defaults.is_single());

        // XDG paths start with `/`, which Windows does not take as absolute, and Linux is the
        // only system that reads them.
        if cfg!(windows) {
            return;
        }

        let xdg = resolve(
            Os::Linux,
            &[
                ("HOME", "/home/a"),
                ("XDG_CONFIG_HOME", "/x/config"),
                ("XDG_DATA_HOME", "/x/data"),
                ("XDG_STATE_HOME", "/x/state"),
                ("XDG_CACHE_HOME", "relative/cache"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ],
            &[],
        );

        assert_eq!(
            paths(&xdg),
            [
                "/x/config/krabb",
                "/x/data/krabb",
                "/x/state/krabb",
                "/home/a/.cache/krabb",
                "/x/state/krabb/run",
            ]
        );
    }

    #[test]
    fn macos_uses_its_library_folders() {
        let layout =
            resolve(Os::Macos, &[("HOME", "/Users/a"), ("TMPDIR", "/var/folders/x/T")], &[]);

        assert_eq!(
            paths(&layout),
            [
                "/Users/a/Library/Application Support/Krabb",
                "/Users/a/Library/Application Support/Krabb",
                "/Users/a/Library/Logs/Krabb",
                "/Users/a/Library/Caches/Krabb",
                "/Users/a/Library/Application Support/Krabb/run",
            ]
        );
    }

    #[test]
    fn windows_keeps_config_roaming_and_the_rest_local() {
        let layout = resolve(
            Os::Windows,
            &[
                ("USERPROFILE", "C:\\Users\\a"),
                ("APPDATA", "C:\\Users\\a\\AppData\\Roaming"),
                ("LOCALAPPDATA", "C:\\Users\\a\\AppData\\Local"),
            ],
            &[],
        );

        let local = Path::new("C:\\Users\\a\\AppData\\Local").join("Krabb");

        assert_eq!(layout.config(), Path::new("C:\\Users\\a\\AppData\\Roaming").join("Krabb"));
        assert_eq!(layout.data(), local);
        assert_eq!(layout.state(), local);
        assert_eq!(layout.cache(), local.join("cache"));
        assert_eq!(layout.runtime(), local.join("run"));
        assert!(!paths(&layout).iter().any(|path| path.contains(".config")));
    }

    #[test]
    fn krabb_home_keeps_every_kind_in_one_folder() {
        for os in [Os::Linux, Os::Macos, Os::Windows] {
            let layout = resolve(os, &[("HOME", "/home/a"), ("KRABB_HOME", "/srv/krabb")], &[]);

            assert_eq!(layout, Layout::single(Path::new("/srv/krabb"), Origin::Home));
            assert!(layout.is_single());
        }

        let empty = resolve(Os::Linux, &[("HOME", "/home/a"), ("KRABB_HOME", "")], &[]);

        assert_eq!(empty.origin(Kind::Data), Origin::Standard);
    }

    #[test]
    fn each_kind_variable_wins_over_home_and_standard() {
        let overrides = [
            ("HOME", "/home/a"),
            ("KRABB_HOME", "/srv/krabb"),
            ("KRABB_CONFIG_DIR", "/o/config"),
            ("KRABB_DATA_DIR", "/o/data"),
            ("KRABB_STATE_DIR", "/o/state"),
            ("KRABB_CACHE_DIR", "/o/cache"),
            ("KRABB_RUNTIME_DIR", "/o/run"),
        ];

        let layout = resolve(Os::Linux, &overrides, &[]);

        assert_eq!(paths(&layout), ["/o/config", "/o/data", "/o/state", "/o/cache", "/o/run"]);
        assert!(Kind::ALL.iter().all(|kind| layout.origin(*kind) == Origin::Variable));

        let one = resolve(Os::Linux, &[("HOME", "/home/a"), ("KRABB_CACHE_DIR", "/o/cache")], &[]);

        assert_eq!(one.cache(), Path::new("/o/cache"));
        assert_eq!(one.origin(Kind::Cache), Origin::Variable);
        assert_eq!(one.data(), Path::new("/home/a/.local/share/krabb"));
        assert_eq!(one.origin(Kind::Data), Origin::Standard);
    }

    #[test]
    fn an_older_home_stays_in_use_until_its_data_moves() {
        let legacy = ["/home/a/.config/krabb/config.toml", "/home/a/.config/krabb/data"];
        let before = resolve(Os::Linux, &[("HOME", "/home/a")], &legacy);

        assert_eq!(before, Layout::single(Path::new("/home/a/.config/krabb"), Origin::Legacy));

        let migrated = ["/home/a/.config/krabb/config.toml", "/home/a/.local/share/krabb"];
        let finished = resolve(Os::Linux, &[("HOME", "/home/a")], &legacy[..1]);

        assert_eq!(finished.origin(Kind::Data), Origin::Standard);

        let after = resolve(Os::Linux, &[("HOME", "/home/a")], &migrated);

        assert_eq!(after.origin(Kind::Data), Origin::Standard);

        let fresh = resolve(Os::Windows, &[("USERPROFILE", "C:\\Users\\a")], &[]);

        assert_eq!(fresh.origin(Kind::Config), Origin::Standard);
    }

    #[test]
    fn locate_keeps_one_folder_homes_as_they_were() {
        let root = Path::new("/srv/krabb");
        let single = Layout::single(root, Origin::Home);

        for relative in
            ["config.toml", "logs/debug", "cache/plugin-index", "run/ipc.token", "data/x"]
        {
            assert_eq!(single.locate(relative), root.join(relative));
        }

        let standard = resolve(Os::Linux, &[("HOME", "/h")], &[]);

        assert_eq!(standard.locate("config.toml"), Path::new("/h/.config/krabb/config.toml"));
        assert_eq!(standard.locate(".metadata.lock"), Path::new("/h/.config/krabb/.metadata.lock"));
        assert_eq!(standard.locate("logs/debug"), Path::new("/h/.local/state/krabb/logs/debug"));

        assert_eq!(
            standard.locate("cache/plugin-index"),
            Path::new("/h/.cache/krabb/plugin-index")
        );

        assert_eq!(
            standard.locate("run/ipc.token"),
            Path::new("/h/.local/state/krabb/run/ipc.token")
        );

        assert_eq!(
            standard.locate("credentials.json"),
            Path::new("/h/.local/share/krabb/credentials.json")
        );

        assert_eq!(standard.locate("plugins/x"), Path::new("/h/.local/share/krabb/plugins/x"));
    }

    #[test]
    fn a_system_install_uses_each_os_system_folders_and_keeps_overrides() {
        let none = |_: &str| None;
        let linux = Layout::resolve_system(Os::Linux, none);

        assert_eq!(
            paths(&linux),
            ["/etc/krabb", "/var/lib/krabb", "/var/log/krabb", "/var/cache/krabb", "/run/krabb"]
        );

        assert!(Kind::ALL.iter().all(|kind| linux.origin(*kind) == Origin::System));
        assert!(!linux.is_single());

        let macos = Layout::resolve_system(Os::Macos, none);

        assert_eq!(macos.config(), Path::new("/Library/Application Support/Krabb"));
        assert_eq!(macos.state(), Path::new("/Library/Logs/Krabb"));
        assert_eq!(macos.cache(), Path::new("/Library/Caches/Krabb"));

        let windows = Layout::resolve_system(Os::Windows, |name| {
            (name == "ProgramData").then(|| OsString::from("D:\\Data"))
        });

        assert_eq!(windows.data(), Path::new("D:\\Data").join("Krabb"));

        let moved = Layout::resolve_system(Os::Linux, |name| {
            (name == "KRABB_DATA_DIR").then(|| OsString::from("/srv/krabb"))
        });

        assert_eq!(moved.data(), Path::new("/srv/krabb"));
        assert_eq!(moved.origin(Kind::Data), Origin::Variable);
        assert_eq!(moved.config(), Path::new("/etc/krabb"));
    }

    #[test]
    fn krabb_home_naming_a_moved_home_finds_where_it_went() {
        let moved = ["/home/a/.config/krabb/moved.json", "/home/a/.config/krabb/moved.settled"];

        let layout = resolve(
            Os::Linux,
            &[("HOME", "/home/a"), ("KRABB_HOME", "/home/a/.config/krabb")],
            &moved,
        );

        assert_eq!(layout.data(), Path::new("/home/a/.local/share/krabb"));
        assert_eq!(layout.origin(Kind::Data), Origin::Standard);

        let updating = [
            "/home/a/.config/krabb/moved.json",
            "/home/a/.config/krabb/updates/recovery/point.json",
        ];

        let during = resolve(
            Os::Linux,
            &[("HOME", "/home/a"), ("KRABB_HOME", "/home/a/.config/krabb")],
            &updating,
        );

        assert_eq!(during.origin(Kind::Data), Origin::Standard);
    }

    #[test]
    fn an_old_folder_rolled_back_by_an_older_krabb_is_the_home_again() {
        let rolled = [
            "/home/a/.config/krabb/moved.json",
            "/home/a/.config/krabb/config.toml",
            "/home/a/.config/krabb/data",
            "/home/a/.local/share/krabb",
        ];

        let pinned = resolve(
            Os::Linux,
            &[("HOME", "/home/a"), ("KRABB_HOME", "/home/a/.config/krabb")],
            &rolled,
        );

        assert_eq!(pinned.data(), Path::new("/home/a/.config/krabb"));
        assert_eq!(pinned.origin(Kind::Data), Origin::Home);

        let unset = resolve(Os::Linux, &[("HOME", "/home/a")], &rolled);

        assert_eq!(unset.data(), Path::new("/home/a/.config/krabb"));
        assert_eq!(unset.origin(Kind::Data), Origin::Legacy);
    }

    #[test]
    fn variables_reproduce_the_layout_in_a_child() {
        let layout = resolve(Os::Linux, &[("HOME", "/home/a")], &[]);

        let variables: BTreeMap<String, OsString> = layout
            .variables()
            .into_iter()
            .map(|(name, path)| (name.to_owned(), path.as_os_str().to_owned()))
            .collect();

        let child = Layout::resolve(Os::Linux, |name| variables.get(name).cloned(), |_| false);

        assert_eq!(paths(&child), paths(&layout));
    }
}
