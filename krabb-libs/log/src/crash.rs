//! Reports of internal errors, kept beside the logs and never sent anywhere.
//!
//! A report says where Krabb failed, not what it was working on: a panic message built while
//! running can quote a conversation or a credential, so only fixed messages are kept.

use std::{
    backtrace::Backtrace,
    collections::BTreeSet,
    fs,
    io::Write,
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
    sync::{Mutex, Once, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

/// How many reports stay; a new one replaces the oldest.
const KEPT: usize = 10;

const FORMAT: &str = "krabb.crash.v1";

/// Fixed openings of standard library messages whose values are only numbers.
const NUMERIC: &str = "index out of bounds: the len is ";

const WITHHELD: &str = "Left out, since it was built while running and could quote your data.";

static PROGRAM: OnceLock<&'static str> = OnceLock::new();

/// The places this process already reported, so a failure that repeats cannot push out the
/// reports of others.
static REPORTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The folder reports are kept in, inside the state folder's logs.
pub fn folder(state: &Path) -> PathBuf {
    state.join("logs").join("crashes")
}

/// Names this process in its reports, as the plugin NAME rather than its file.
pub(crate) fn name(name: &'static str) {
    let _ = PROGRAM.set(name);
}

/// Saves a report in FOLDER whenever this process panics, after the usual message.
pub(crate) fn install(folder: PathBuf) {
    static INSTALLED: Once = Once::new();

    INSTALLED.call_once(|| {
        let previous = panic::take_hook();

        panic::set_hook(Box::new(move |info| {
            previous(info);

            if let Some(path) = save(&folder, info) {
                // `eprintln!` panics when nobody reads stderr anymore, which would end the process.
                let _ = writeln!(
                    std::io::stderr(),
                    "Krabb saved a crash report at {}.\nIt stays on this computer unless you \
                     share it.",
                    path.display()
                );
            }
        }));
    });
}

/// Writes the report for INFO, or nothing when its place was already reported or the folder
/// cannot be written.
fn save(folder: &Path, info: &PanicHookInfo<'_>) -> Option<PathBuf> {
    let location = info.location().map(ToString::to_string).unwrap_or_default();

    // Never waits: a panic inside this block would otherwise hang instead of ending.
    if !REPORTED.try_lock().ok()?.insert(location.clone()) {
        return None;
    }

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let program = program();

    let report = serde_json::json!({
        "format": FORMAT,
        "created": krabb_date::format_datetime(now.as_secs()),
        "program": program,
        "version": env!("CARGO_PKG_VERSION"),
        "commit": option_env!("KRABB_COMMIT"),
        "system": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH},
        "thread": std::thread::current().name(),
        "location": anonymous(&location),
        "message": message(info),
        "backtrace": Backtrace::force_capture()
            .to_string()
            .lines()
            .map(|line| anonymous(line.trim_end()))
            .collect::<Vec<_>>(),
    });

    super::create_private_dir(folder).ok()?;

    let path = folder.join(format!("{program}-{}.json", place(&location)));

    write(&path, &serde_json::to_vec_pretty(&report).ok()?).ok()?;
    trim(folder);

    Some(path)
}

/// LOCATION as part of a file name, so a process that fails there at every start replaces its
/// own report instead of pushing out the others.
fn place(location: &str) -> String {
    let place = location.rsplit(['/', '\\']).next().unwrap_or_default();

    // The same file name can exist in several crates, so the whole path tells them apart.
    let sum = location
        .bytes()
        .fold(0_u32, |sum, byte| sum.wrapping_mul(31).wrapping_add(u32::from(byte)));

    let name = place
        .chars()
        .map(|value| if value.is_ascii_alphanumeric() { value } else { '-' })
        .collect::<String>();

    format!("{name}-{sum:08x}")
}

/// Written plainly, without the files a transaction leaves when the process ends during it. A
/// report cut short is skipped by whoever reads it.
fn write(path: &Path, report: &[u8]) -> std::io::Result<()> {
    let _ = fs::remove_file(path);

    let mut options = fs::OpenOptions::new();

    options.write(true).create_new(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }

    options.open(path)?.write_all(report)?;

    krabb_file::private(path)
}

/// Removes the oldest reports past `KEPT`.
fn trim(folder: &Path) {
    let mut reports = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "json"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect::<Vec<_>>();

    reports.sort();

    for (_, path) in reports.iter().rev().skip(KEPT) {
        let _ = fs::remove_file(path);
    }
}

fn program() -> String {
    if let Some(name) = PROGRAM.get() {
        return (*name).to_owned();
    }

    std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "krabb".to_owned())
}

/// The panic message when it is fixed text or carries only numbers.
fn message(info: &PanicHookInfo<'_>) -> String {
    if let Some(text) = info.payload().downcast_ref::<&'static str>() {
        return (*text).to_owned();
    }

    info.payload()
        .downcast_ref::<String>()
        .filter(|text| text.starts_with(NUMERIC))
        .cloned()
        .unwrap_or_else(|| WITHHELD.to_owned())
}

/// TEXT with every home folder, which names a person, shown as `~`. Paths in a report come from
/// where Krabb was built, which can be another account of this computer.
fn anonymous(text: &str) -> String {
    let ends = |rest: &str| rest.is_empty() || rest.starts_with(['/', '\\', ':']);
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;

    let own = std::env::home_dir();
    let own = own.as_deref().and_then(Path::to_str).filter(|home| home.len() > 1);

    while let Some(value) = rest.chars().next() {
        let inside = shown.ends_with(|before: char| before.is_alphanumeric());

        let home = own
            .filter(|home| rest.strip_prefix(home).is_some_and(ends))
            .map(str::len)
            .or_else(|| account(rest))
            .filter(|_| !inside);

        let taken = home.unwrap_or(value.len_utf8());

        shown.push_str(if home.is_some() { "~" } else { &rest[..taken] });

        rest = &rest[taken..];
    }

    shown
}

/// The length of the home folder TEXT starts with, wherever systems keep them.
fn account(text: &str) -> Option<usize> {
    // Windows paths start with a drive, such as `C:`.
    let drive = usize::from(text.as_bytes().get(1) == Some(&b':')) * 2;
    let path = text.get(drive..)?;

    let root =
        ["/home/", "/Users/", "\\Users\\"].into_iter().find(|root| path.starts_with(root))?;
    let name = path[root.len()..].split(['/', '\\']).next()?;

    (!name.is_empty()).then_some(drive + root.len() + name.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_account_in_a_path_is_hidden() {
        for (text, shown) in [
            (
                "at /home/alice/.cargo/registry/src/x/lib.rs:3:1",
                "at ~/.cargo/registry/src/x/lib.rs:3:1",
            ),
            ("/Users/alice/krabb", "~/krabb"),
            (r"C:\Users\Alice B\krabb", r"~\krabb"),
            ("/srv/home/alice/x", "/srv/home/alice/x"),
            ("krabb-runtime/src/caf\u{e9}.rs:1:1", "krabb-runtime/src/caf\u{e9}.rs:1:1"),
        ] {
            assert_eq!(anonymous(text), shown);
        }
    }

    #[test]
    fn one_place_has_one_name() {
        assert_eq!(place("a/src/main.rs:3:1"), place("a/src/main.rs:3:1"));
        assert_ne!(place("a/src/main.rs:3:1"), place("b/src/main.rs:3:1"));
        assert!(place("a/src/main.rs:3:1").starts_with("main-rs-3-1-"));
    }
}
