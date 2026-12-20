//! `/update`: a channel's owner previews a Krabb update and confirms it with a code, and the
//! daemon runs it outside the agent's shell and the service it stops, then reports back.

use super::*;

/// The longest a preview may take: it downloads and verifies the release, as `krabb update` does.
#[cfg(not(test))]
const PREVIEW: Duration = Duration::from_secs(5 * 60);

const USAGE: &str = "Send /update to see what changes, then confirm it with the code it gives.";

/// A previewed update waiting for its code, by conversation and sender.
struct Pending {
    code: String,
    expires: Instant,
    version: String,
    accepted: String,
}

static PENDING_UPDATES: std::sync::LazyLock<Mutex<BTreeMap<(String, String), Pending>>> =
    std::sync::LazyLock::new(|| Mutex::new(BTreeMap::new()));

pub(super) async fn update(
    host: &Host<'_>,
    caller: &Caller<'_>,
    arguments: &str,
) -> Result<Reply, PluginError> {
    let Some(home) = host.home else {
        return Ok("Updates are not available here.".into());
    };

    // The model never starts an update: the person reads the preview and sends the code.
    if caller.origin == Origin::Tool {
        return Ok("Tell the user to send /update, which shows what changes and asks them to \
                   confirm it. Never update Krabb with a shell command."
            .into());
    }

    match arguments.trim() {
        "" => preview(home, caller).await,

        code if code.len() == 4 && code.bytes().all(|byte| byte.is_ascii_digit()) => {
            confirm(host, home, caller, code)
        }

        _ => Ok(USAGE.into()),
    }
}

async fn preview(home: &Path, caller: &Caller<'_>) -> Result<Reply, PluginError> {
    let value = match staged(home).await {
        Ok(value) => value,
        Err(reason) => return Ok(format!("Krabb could not prepare the update: {reason}").into()),
    };

    if value["status"] == "current" {
        return Ok(format!("Krabb {VERSION} is up to date.").into());
    }

    let Some(to) = value["to"].as_str().filter(|to| releases::valid_version(to)) else {
        return Ok("Krabb could not prepare the update: its preview named no release.".into());
    };

    let widened = strings(&value["widened"]);

    let Some(code) = remember(caller, to, &widened)? else {
        return Ok("Too many confirmations are pending, so try again in a few minutes.".into());
    };

    Ok(shown(&value, to, &widened, &code))
}

/// The preview as a reply: what moves, the new access the code approves, and how to confirm.
fn shown(value: &Value, to: &str, widened: &[String], code: &str) -> Reply {
    let plugins = value["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|plugin| {
            let (id, from, to) =
                (plugin["id"].as_str()?, plugin["from"].as_str()?, plugin["to"].as_str()?);

            Some(format!("{id}: {from} → {to}"))
        })
        .collect::<Vec<_>>();

    let mut reply = Reply::new(format!("Krabb {VERSION} → {to} is ready to install."));

    if !plugins.is_empty() {
        reply = reply.branch("Plugins", plugins);
    }

    if !widened.is_empty() {
        reply = reply.branch("New access, approved by your code", widened.to_vec());
    }

    let restart = if value["restart"] == true {
        "Krabb restarts, so replies pause until it is back, and I'll write here when it's done."
    } else {
        "I'll write here when it's done."
    };

    reply.note(format!(
        "{restart}\nA recovery point is kept.\nTo update, send /update {code} within two minutes."
    ))
}

/// Saves a fresh code for CALLER's update to VERSION, approving WIDENED, unless too many wait.
fn remember(
    caller: &Caller<'_>,
    version: &str,
    widened: &[String],
) -> Result<Option<String>, PluginError> {
    let mut pending = PENDING_UPDATES.lock().map_err(|_| state::POISONED)?;
    let now = Instant::now();

    pending.retain(|_, waiting| waiting.expires > now);

    if pending.len() >= PENDING {
        return Ok(None);
    }

    let mut bytes = [0_u8; 4];

    getrandom::fill(&mut bytes)?;

    let code = format!("{:04}", u32::from_le_bytes(bytes) % 10_000);

    pending.insert(
        key(caller),
        Pending {
            code: code.clone(),
            expires: now + CONFIRM,
            version: version.to_owned(),
            accepted: crate::upgrade::access_digest(widened),
        },
    );

    Ok(Some(code))
}

/// Starts the previewed update once the same sender sends its code in time.
fn confirm(
    host: &Host<'_>,
    home: &Path,
    caller: &Caller<'_>,
    code: &str,
) -> Result<Reply, PluginError> {
    let mut pending = PENDING_UPDATES.lock().map_err(|_| state::POISONED)?;
    let now = Instant::now();

    pending.retain(|_, waiting| waiting.expires > now);

    let matches = pending.get(&key(caller)).is_some_and(|waiting| waiting.code == code);

    let Some(waiting) = matches.then(|| pending.remove(&key(caller))).flatten() else {
        return Ok("That code is not valid or has expired.\nSend /update for a new one.".into());
    };

    drop(pending);

    let started = crate::now();

    if let Err(error) = crate::autoupdate::launch::requested(
        home,
        &waiting.version,
        caller.session,
        &waiting.accepted,
    ) {
        warn!(%error, "The update a conversation asked for could not start.");

        return Ok(
            format!("Krabb could not start the update: {}", sentence(error.to_string())).into()
        );
    }

    info!(version = %waiting.version, session = caller.session, "Update started by command.");

    tokio::spawn(crate::autoupdate::follow(home.to_path_buf(), Arc::clone(host.sessions), started));

    Ok(format!("Updating Krabb to {}. I'll write here when it's done.", waiting.version).into())
}

fn key(caller: &Caller<'_>) -> (String, String) {
    (caller.session.to_owned(), caller.sender.unwrap_or("user").to_owned())
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// The update preview `krabb update --json` gives for HOME: it downloads and verifies the
/// newest release without installing it, as a person's preview in a terminal does.
#[cfg(not(test))]
async fn staged(home: &Path) -> Result<Value, String> {
    if let Some(manager) = crate::managed::current() {
        return Err(manager.refusal());
    }

    let channel = crate::channel::current().map_err(|error| error.to_string())?.channel;

    if channel.branch().is_some() {
        return Err(format!(
            "Krabb builds from the {} branch, so update it with `krabb update` in a terminal.",
            channel.as_str()
        ));
    }

    let krabb = crate::autoupdate::launch::executable().map_err(|error| error.to_string())?;

    let mut command = tokio::process::Command::new(krabb);

    command
        .args(["update", "--json"])
        .envs(crate::home::child_variables(home))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);

    let output = tokio::time::timeout(PREVIEW, command.output())
        .await
        .map_err(|_| "the preview took too long".to_owned())?
        .map_err(|error| error.to_string())?;

    previewed(&output.stdout, &output.stderr)
}

/// The JSON `krabb update --json` printed, or the error it gave, from STDOUT or STDERR.
pub(super) fn previewed(stdout: &[u8], stderr: &[u8]) -> Result<Value, String> {
    let parsed =
        [stdout, stderr].into_iter().find_map(|bytes| serde_json::from_slice::<Value>(bytes).ok());

    match parsed {
        Some(value) if value["error"].is_string() => {
            Err(value["error"].as_str().unwrap_or_default().to_owned())
        }

        Some(value) => Ok(value),

        None => {
            let text = String::from_utf8_lossy(stderr);
            let line = text.lines().find(|line| !line.trim().is_empty());

            Err(line.unwrap_or("the preview gave no answer").trim().to_owned())
        }
    }
}

#[cfg(test)]
pub(super) static PREVIEWS: std::sync::LazyLock<Mutex<BTreeMap<PathBuf, Value>>> =
    std::sync::LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Tests stand in for the release with a preview they set for their own home.
#[cfg(test)]
async fn staged(home: &Path) -> Result<Value, String> {
    let preview = PREVIEWS.lock().unwrap().get(home).cloned();

    preview
        .ok_or_else(|| "no preview".to_owned())
        .and_then(|value| previewed(value.to_string().as_bytes(), b""))
}
