//! Confines a command to one folder with the operating system's own sandbox.

use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

#[cfg(target_os = "linux")]
use std::{os::fd::OwnedFd, sync::Arc};

static TEMPS: AtomicU64 = AtomicU64::new(0);

/// The variable that hands a program the secret naming this machine's sandboxes; confined
/// commands never inherit it.
pub const SANDBOX_KEY: &str = "KRABB_SANDBOX_KEY";

/// The operating system sandbox that confines commands on this machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mechanism {
    Landlock,
    Seatbelt,
    AppContainer,
}

impl Mechanism {
    /// The sandbox this machine offers, detected once per process.
    pub fn current() -> Option<Self> {
        static CURRENT: OnceLock<Option<Mechanism>> = OnceLock::new();

        *CURRENT.get_or_init(detect)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Landlock => "Landlock",
            Self::Seatbelt => "the macOS sandbox",
            Self::AppContainer => "a Windows AppContainer",
        }
    }
}

// Only these architectures have a seccomp filter that covers every way to open a Unix socket.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
fn detect() -> Option<Mechanism> {
    crate::landlock::handled(crate::landlock::abi()).map(|_| Mechanism::Landlock)
}

#[cfg(target_os = "macos")]
fn detect() -> Option<Mechanism> {
    crate::seatbelt::available().then_some(Mechanism::Seatbelt)
}

#[cfg(windows)]
fn detect() -> Option<Mechanism> {
    Some(Mechanism::AppContainer)
}

#[cfg(not(any(
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")),
    target_os = "macos",
    windows
)))]
fn detect() -> Option<Mechanism> {
    None
}

/// Whether commands can be confined to ROOTS on this machine: it has an OS sandbox and every
/// root exists.
pub fn supports(roots: &[PathBuf]) -> bool {
    Mechanism::current().is_some() && roots.iter().all(|root| root.canonicalize().is_ok())
}

/// The folders a confined command that starts in ROOT reaches at the host's reach LEVEL:
/// `workspace` (or none) only ROOT, `home` also reads the user's HOME, and `system` reads the
/// whole filesystem, each minus the hidden paths; `host` runs unconfined, so it has no folders.
pub fn roots(level: Option<&str>, root: &Path, home: Option<&Path>) -> Option<Vec<PathBuf>> {
    let mut roots = vec![root.to_path_buf()];

    match level {
        Some("host") => return None,
        Some("system") => roots.push(PathBuf::from("/")),
        Some("home") => roots.extend(home.map(Path::to_path_buf)),

        _ => {}
    }

    Some(roots)
}

/// PATH resolved, without the `\\?\` prefix Windows adds, which cmd and some programs cannot
/// use as a folder.
fn canonical(path: &Path) -> io::Result<PathBuf> {
    let real = path.canonicalize()?;

    #[cfg(windows)]
    let real = crate::appcontainer::plain(&real);

    Ok(real)
}

/// The program that starts confined commands: this one, which runs the helper first thing.
#[cfg(windows)]
fn helper() -> io::Result<PathBuf> {
    // Test harnesses cannot run the helper, so tests name a binary Cargo built for them.
    #[cfg(debug_assertions)]
    if let Some(helper) = std::env::var_os("KRABB_CONFINE_EXE") {
        return Ok(PathBuf::from(helper));
    }

    std::env::current_exe()
}

/// PATH with its longest existing prefix resolved, so a hidden file that does not exist yet
/// still names the folder it would appear in.
fn resolve(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut prefix = path;

    loop {
        if let Ok(real) = canonical(prefix) {
            return rest.iter().rev().fold(real, |path, part| path.join(part));
        }

        let (Some(parent), Some(name)) = (prefix.parent(), prefix.file_name()) else {
            return path.to_path_buf();
        };

        rest.push(name.to_owned());
        prefix = parent;
    }
}

/// What a sandbox grants for ROOTS: each root minus the HIDDEN paths below it, with whether
/// commands may write there. The first root, where commands start, is the only writable one, so
/// a wider level never lets a command plant a login script or a service unit that later runs
/// outside the sandbox. It is granted on purpose, so a hidden path at or above it does not narrow
/// it: the workspace inside Krabb's home stays reachable while the rest of that home does not.
/// Any other root inside a hidden path is left out whole.
#[cfg(not(windows))]
fn granted(roots: &[PathBuf], hidden: &[PathBuf]) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut parts = Vec::new();

    for (index, root) in roots.iter().enumerate() {
        if index > 0 && hidden.iter().any(|path| root.starts_with(path)) {
            continue;
        }

        let below = hidden
            .iter()
            .filter(|path| path.starts_with(root) && *path != root)
            .cloned()
            .collect::<Vec<_>>();

        let writable = index == 0;

        parts.extend(carve(root, &below)?.into_iter().map(|part| (part, writable)));
    }

    parts.sort();
    parts.dedup();
    Ok(parts)
}

/// The parts of ROOT a sandbox can grant whole while every HIDDEN path stays out of reach: ROOT
/// itself when it holds none of them, otherwise each entry beside the way to one. A symbolic
/// link counts as its target, since the sandbox follows it, and one that does not lead further
/// below ROOT is left out, so carving never loops and never reaches past ROOT.
#[cfg(not(windows))]
fn carve(root: &Path, hidden: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    if !hidden.iter().any(|path| path.starts_with(root)) {
        return Ok(vec![root.to_path_buf()]);
    }

    let mut parts = Vec::new();

    // Other programs create and remove folders here while the walk runs, such as temporary
    // ones; one that is gone holds nothing left to grant.
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(parts),
        Err(error) => return Err(error),
    };

    for entry in entries {
        let Ok(target) = entry.and_then(|entry| entry.path().canonicalize()) else {
            continue;
        };

        let below = target.starts_with(root) && target != root;

        if !below || hidden.iter().any(|path| target.starts_with(path)) {
            continue;
        }

        parts.extend(carve(&target, hidden)?);
    }

    Ok(parts)
}

/// The parts of the SYSTEM paths commands read that hold none of the HIDDEN paths, since a
/// system install keeps its own folders there, in `/etc/krabb` or `/Library`. A system path this
/// machine lacks is left out. A carved path is granted entry by entry, so an entry added later
/// stays out of reach until the next sandbox, which each tool call builds afresh.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn system_reads(system: &[&str], hidden: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut parts = Vec::new();

    for path in system {
        let Ok(path) = Path::new(path).canonicalize() else {
            continue;
        };

        parts.extend(carve(&path, hidden)?);
    }

    Ok(parts)
}

/// A sandbox that lets commands read and write only some folders and a private temporary
/// folder, and read the system paths needed to run programs.
#[derive(Debug)]
pub struct Confinement {
    roots: Vec<PathBuf>,
    temp: PathBuf,

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    granted: Vec<(PathBuf, bool)>,

    #[cfg(target_os = "macos")]
    system: Vec<PathBuf>,

    #[cfg(target_os = "macos")]
    hidden: Vec<PathBuf>,

    #[cfg(target_os = "linux")]
    ruleset: Arc<OwnedFd>,

    #[cfg(windows)]
    mode: crate::appcontainer::Mode,

    #[cfg(windows)]
    helper: PathBuf,
}

impl Confinement {
    /// Prepares a sandbox that reaches ROOTS, the first being where commands start, and keeps
    /// every HIDDEN path below them out of reach. It refuses when the system has no sandbox or a
    /// root is missing.
    pub fn new(roots: &[PathBuf], hidden: &[PathBuf]) -> io::Result<Self> {
        let Some(mechanism) = Mechanism::current() else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This system has no OS sandbox.",
            ));
        };

        if roots.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "A sandbox needs a folder."));
        }

        let roots = roots.iter().map(|root| canonical(root)).collect::<io::Result<Vec<_>>>()?;
        let hidden = hidden.iter().map(|path| resolve(path)).collect::<Vec<_>>();

        // Windows hides paths with access entries and labels instead of granting around them,
        // so it never walks a granted folder.
        #[cfg(windows)]
        let granted = vec![(roots[0].clone(), true)];

        #[cfg(not(windows))]
        let granted = granted(&roots, &hidden)?;

        let temp = temp()?;

        let confinement = Self::build(mechanism, roots, granted, hidden, temp.clone());

        if confinement.is_err() {
            let _ = std::fs::remove_dir_all(&temp);
        }

        confinement
    }

    #[cfg(target_os = "linux")]
    fn build(
        _: Mechanism,
        roots: Vec<PathBuf>,
        granted: Vec<(PathBuf, bool)>,
        hidden: Vec<PathBuf>,
        temp: PathBuf,
    ) -> io::Result<Self> {
        let mut rules = granted.clone();

        rules.push((temp.clone(), true));

        let system = system_reads(&crate::landlock::SYSTEM, &hidden)?;
        let required = roots.iter().cloned().chain(Some(temp.clone())).collect::<Vec<_>>();
        let ruleset = crate::landlock::ruleset(&rules, &required, &system, crate::landlock::abi())?;

        Ok(Self { roots, temp, granted, ruleset: Arc::new(ruleset) })
    }

    #[cfg(target_os = "macos")]
    fn build(
        _: Mechanism,
        roots: Vec<PathBuf>,
        granted: Vec<(PathBuf, bool)>,
        hidden: Vec<PathBuf>,
        temp: PathBuf,
    ) -> io::Result<Self> {
        let system = system_reads(&crate::seatbelt::SYSTEM, &hidden)?;

        Ok(Self { roots, temp, granted, system, hidden })
    }

    #[cfg(windows)]
    fn build(
        _: Mechanism,
        roots: Vec<PathBuf>,
        granted: Vec<(PathBuf, bool)>,
        hidden: Vec<PathBuf>,
        temp: PathBuf,
    ) -> io::Result<Self> {
        use crate::appcontainer::{Mode, container, prepare};

        // One folder fits an AppContainer; reading the person's files too needs low integrity.
        let mode = if roots.len() > 1 { Mode::Low } else { Mode::Container(container(&roots[0])) };

        let hidden = hidden.iter().map(PathBuf::as_path).collect::<Vec<_>>();

        prepare(&mode, &roots[0], &temp, &hidden)?;

        Ok(Self { roots, temp, granted, mode, helper: helper()? })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn build(
        _: Mechanism,
        roots: Vec<PathBuf>,
        granted: Vec<(PathBuf, bool)>,
        _: Vec<PathBuf>,
        temp: PathBuf,
    ) -> io::Result<Self> {
        Ok(Self { roots, temp, granted })
    }

    /// The folder commands start in.
    pub fn root(&self) -> &Path {
        &self.roots[0]
    }

    pub fn temp(&self) -> &Path {
        &self.temp
    }

    /// A command for PROGRAM that runs inside this sandbox with its temporary folder as home, so
    /// programs can keep caches and settings even where the rest is read-only.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = self.wrap(program.as_ref());

        for name in ["TMPDIR", "TMP", "TEMP", "HOME"] {
            command.env(name, &self.temp);
        }

        // Windows programs keep their settings and caches in the profile folders, not HOME, and
        // the sandbox cannot reach the person's real ones, nor should it learn where they are.
        #[cfg(windows)]
        {
            for name in ["USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
                command.env(name, &self.temp);
            }

            command.env_remove("HOMEDRIVE").env_remove("HOMEPATH");
        }

        for name in ["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"] {
            command.env_remove(name);
        }

        command.env_remove(SANDBOX_KEY);

        command
    }

    #[cfg(target_os = "linux")]
    fn wrap(&self, program: &OsStr) -> Command {
        let mut command = Command::new(program);

        crate::landlock::restrict(&mut command, Arc::clone(&self.ruleset));
        command
    }

    #[cfg(target_os = "macos")]
    fn wrap(&self, program: &OsStr) -> Command {
        let mut command = Command::new(crate::seatbelt::PROGRAM);

        let writable = self.granted.iter().map(|(_, writable)| *writable).collect::<Vec<_>>();

        command
            .arg("-p")
            .arg(crate::seatbelt::profile(self.system.len(), self.hidden.len(), &writable))
            .arg("-D")
            .arg(define("TEMP", &self.temp));

        for (index, path) in self.system.iter().enumerate() {
            command.arg("-D").arg(define(&format!("SYSTEM{index}"), path));
        }

        for (index, path) in self.hidden.iter().enumerate() {
            command.arg("-D").arg(define(&format!("HIDDEN{index}"), path));
        }

        for (index, (path, _)) in self.granted.iter().enumerate() {
            command.arg("-D").arg(define(&format!("GRANT{index}"), path));
        }

        command.arg(program);
        command
    }

    // The helper in this same binary starts PROGRAM with the confined token.
    #[cfg(windows)]
    fn wrap(&self, program: &OsStr) -> Command {
        let mut command = Command::new(&self.helper);

        command.arg(crate::appcontainer::FLAG).arg(self.mode.spec());
        command.arg(crate::appcontainer::locate(program));
        command
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn wrap(&self, program: &OsStr) -> Command {
        Command::new(program)
    }
}

impl Drop for Confinement {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn define(name: &str, path: &Path) -> OsString {
    let mut value = OsString::from(name);

    value.push("=");
    value.push(path);
    value
}

fn temp() -> io::Result<PathBuf> {
    let parent = canonical(&std::env::temp_dir())?;

    for _ in 0..16 {
        let nonce = TEMPS.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("krabb-sandbox-{}-{nonce}", std::process::id()));

        #[cfg(unix)]
        let builder = {
            let mut builder = std::fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };

        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();

        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Could not allocate a private sandbox folder.",
    ))
}

#[cfg(test)]
mod tests {
    use super::{Confinement, Mechanism, define, supports};

    use std::path::{Path, PathBuf};

    #[cfg(target_os = "linux")]
    fn euid() -> u32 {
        // SAFETY: geteuid takes no arguments and cannot fail.
        unsafe { libc::geteuid() }
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("krabb-confinement-{name}-{}", std::process::id()));

            let _ = std::fs::remove_dir_all(&path);

            std::fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn keeps_hidden_paths_out_of_the_system_reads() {
        let system = Folder::new("system");

        for name in ["keep", "krabb"] {
            std::fs::create_dir(system.0.join(name)).unwrap();
        }

        let root = system.0.to_str().unwrap();
        let reads = super::system_reads(&[root, "/krabb-missing"], &[system.0.join("krabb")]);

        assert_eq!(reads.unwrap(), vec![system.0.join("keep")]);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn run(confinement: &Confinement, root: &Path, script: &str) -> std::process::Output {
        let mut command = confinement.command("sh");

        command.args(["-c", script]).current_dir(root).output().unwrap()
    }

    #[test]
    fn refuses_missing_or_absent_roots() {
        let root = Folder::new("missing");

        assert!(!supports(&[root.0.join("missing")]));
        assert!(Confinement::new(&[], &[]).is_err());
        assert!(Confinement::new(&[root.0.join("missing")], &[]).is_err());
        assert_eq!(define("TEMP", Path::new("/a b")), "TEMP=/a b");
    }

    #[cfg(unix)]
    #[test]
    fn grants_everything_beside_the_hidden_paths_and_nothing_outside() {
        let home = Folder::new("carve");
        let outside = Folder::new("carve-outside");
        let krabb = home.0.join(".config/krabb");
        let workspace = krabb.join("workspace");

        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(home.0.join(".config/editor")).unwrap();
        std::fs::create_dir_all(home.0.join("notes")).unwrap();
        std::fs::write(home.0.join(".profile"), "x").unwrap();
        std::os::unix::fs::symlink(&krabb, home.0.join("shortcut")).unwrap();
        std::os::unix::fs::symlink(&outside.0, home.0.join("away")).unwrap();
        std::os::unix::fs::symlink(&home.0, home.0.join(".config/up")).unwrap();

        let hidden = vec![krabb.clone(), super::resolve(&home.0.join("notes/key.pem"))];
        let parts = super::granted(&[workspace.clone(), home.0.clone()], &hidden).unwrap();

        assert_eq!(
            parts,
            vec![
                (home.0.join(".config/editor"), false),
                (workspace.clone(), true),
                (home.0.join(".profile"), false),
            ]
        );

        let alone = super::granted(std::slice::from_ref(&workspace), &hidden).unwrap();

        assert_eq!(alone, vec![(workspace.clone(), true)]);

        let behind = super::granted(&[workspace.clone(), krabb.join("data")], &hidden).unwrap();

        assert_eq!(
            behind,
            vec![(workspace, true)],
            "a later root inside a hidden path is left out"
        );
    }

    #[test]
    fn names_each_mechanism() {
        assert_eq!(Mechanism::Landlock.name(), "Landlock");
        assert_eq!(Mechanism::Seatbelt.name(), "the macOS sandbox");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn confines_commands_to_the_root_and_temporary_folder() {
        if cfg!(target_os = "linux") && Mechanism::current().is_none() {
            eprintln!("Landlock is unavailable; skipping the confinement test.");
            return;
        }

        let root = Folder::new("root");
        let home = Folder::new("home");
        let outside = Folder::new("outside");
        let credentials = home.0.join("credentials");

        std::fs::write(&credentials, "secret").unwrap();
        std::fs::write(outside.0.join("note"), "outside").unwrap();

        assert!(supports(std::slice::from_ref(&root.0)));

        let confinement =
            Confinement::new(std::slice::from_ref(&root.0), std::slice::from_ref(&home.0)).unwrap();

        let temp = confinement.temp().to_path_buf();

        assert_eq!(confinement.root(), root.0);
        assert!(temp.is_dir());

        let inside = run(
            &confinement,
            &root.0,
            "printf inside > note && cat note && printf scratch > \"$TMPDIR/x\" && cat \"$HOME/x\" \
             && printf x > /dev/null",
        );

        assert!(inside.status.success(), "{}", String::from_utf8_lossy(&inside.stderr));
        assert_eq!(inside.stdout, b"insidescratch");

        let read = run(&confinement, &root.0, &format!("cat '{}'", credentials.display()));

        assert!(!read.status.success());
        assert!(!String::from_utf8_lossy(&read.stdout).contains("secret"));

        let listed = run(&confinement, &root.0, &format!("ls '{}'", outside.0.display()));

        assert!(!listed.status.success());

        let written =
            run(&confinement, &root.0, &format!("printf x > '{}/new'", outside.0.display()));

        assert!(!written.status.success());
        assert!(!outside.0.join("new").exists());

        let moved = run(&confinement, &root.0, &format!("mv note '{}/moved'", outside.0.display()));

        assert!(!moved.status.success());
        assert!(root.0.join("note").exists());

        let socket = outside.0.join("agent.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();

        // Exit status 3 means the connection failed inside the sandbox, so a missing python3 or
        // any other error cannot pass for a refusal.
        let connect = format!(
            "python3 -c \"import socket, sys\ntry:\n    socket.socket(socket.AF_UNIX).connect('{}')\nexcept OSError:\n    sys.exit(3)\"",
            socket.display()
        );

        let agent = run(&confinement, &root.0, &connect);

        assert_eq!(agent.status.code(), Some(3), "{}", String::from_utf8_lossy(&agent.stderr));

        #[cfg(target_os = "linux")]
        if euid() == 0 {
            let status = run(&confinement, &root.0, "grep CapEff /proc/self/status");

            assert!(
                String::from_utf8_lossy(&status.stdout).trim().ends_with("0000000000000000"),
                "a confined root command kept capabilities"
            );
        }

        drop(confinement);

        assert!(!temp.exists());
    }
}
