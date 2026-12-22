//! Reports of internal errors, kept beside the logs and never sent anywhere.
//!
//! A report says where Krabb failed, not what it was working on: a panic message built while
//! running can quote a conversation or a credential, so only fixed messages are kept.

use std::{
    backtrace::Backtrace,
    collections::BTreeSet,
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
    sync::{Mutex, Once, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

/// How many reports stay; a new one replaces the oldest.
const KEPT: usize = 10;

/// Far more than `KEPT` reports need, so only their number decides.
const SIZE: u64 = 64 * 1024 * 1024;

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
                eprintln!(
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

    let date = super::date_stamp();
    let path = folder.join(format!("{date}-{program}-{}.json", now.as_nanos()));

    krabb_file::save(&path, serde_json::to_vec_pretty(&report).ok()?).ok()?;

    let _ = krabb_file::private(&path);
    let _ = krabb_file::trim(folder, SIZE, KEPT, std::time::Duration::MAX);

    Some(path)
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

/// TEXT with the person's home folder, which names them, shown as `~`. Paths in a report come
/// from where Krabb was built, which is this computer for a local build.
fn anonymous(text: &str) -> String {
    match std::env::home_dir().as_deref().and_then(Path::to_str) {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text.to_owned(),
    }
}
