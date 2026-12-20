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

/// What `krabb update --json` previews, or finds current.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Preview {
    pub status: String,
    to: String,
    plugins: Vec<Plugin>,
    widened: Vec<String>,
    restart: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Plugin {
    id: String,
    from: String,
    to: String,
}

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

    if let Some(refusal) = refusal(caller) {
        return Ok(refusal.into());
    }

    match arguments.trim() {
        "" => preview(home, caller).await,

        code if code.len() == 4 && code.bytes().all(|byte| byte.is_ascii_digit()) => {
            confirm(host, home, caller, code)
        }

        _ => Ok(USAGE.into()),
    }
}

/// Why CALLER cannot update from here: a group would read the new access and any failure, and
/// the update reports back to the conversation by its ID, which travels as an argument.
fn refusal(caller: &Caller<'_>) -> Option<&'static str> {
    if caller.channel() && !caller.private {
        return Some("Send /update in a private chat with me.");
    }

    (!state::valid(caller.session)).then_some(
        "This conversation cannot hear back from an update.\nRun `krabb update` in a terminal \
         instead.",
    )
}

async fn preview(home: &Path, caller: &Caller<'_>) -> Result<Reply, PluginError> {
    // Settling an interrupted update may stop the service, and the preview runs inside it.
    if crate::upgrade::unsettled(home) {
        return Ok(
            "An earlier update is still settling.\nRun `krabb status` on Krabb's machine to \
                   finish it."
                .into(),
        );
    }

    let preview = match staged(home).await {
        Ok(preview) => preview,

        Err(reason) => {
            // A release address may carry credentials, and this reply goes to a chat.
            let reason = crate::autoupdate::record::redacted(&reason);

            return Ok(format!("Krabb could not prepare the update: {reason}").into());
        }
    };

    if preview.status == "current" {
        return Ok(format!("Krabb {VERSION} is up to date.").into());
    }

    if !releases::valid_version(&preview.to) {
        return Ok("Krabb could not prepare the update: its preview named no release.".into());
    }

    let Some(code) = remember(caller, &preview)? else {
        return Ok("Too many confirmations are pending, so try again in a few minutes.".into());
    };

    Ok(shown(&preview, &code))
}

/// The preview as a reply: what moves, the new access the code approves, and how to confirm.
fn shown(preview: &Preview, code: &str) -> Reply {
    let plugins = preview
        .plugins
        .iter()
        .map(|plugin| format!("{}: {} → {}", plugin.id, plugin.from, plugin.to))
        .collect::<Vec<_>>();

    let mut reply = Reply::new(format!("Krabb {VERSION} → {} is ready to install.", preview.to));

    if !plugins.is_empty() {
        reply = reply.branch("Plugins", plugins);
    }

    if !preview.widened.is_empty() {
        reply = reply.branch("New access your code approves", preview.widened.clone());
    }

    let restart = if preview.restart {
        "Krabb restarts, so replies pause until it is back, and I'll write here when it's done."
    } else {
        "I'll write here when it's done."
    };

    reply.note(format!(
        "{restart}\nA recovery point is kept.\nTo update, send /update {code} within two minutes."
    ))
}

/// Saves a fresh code for CALLER's update to what PREVIEW showed, unless too many wait.
fn remember(caller: &Caller<'_>, preview: &Preview) -> Result<Option<String>, PluginError> {
    let mut pending = PENDING_UPDATES.lock().map_err(|_| state::POISONED)?;
    let now = Instant::now();

    pending.retain(|_, waiting| waiting.expires > now);

    if pending.len() >= PENDING {
        return Ok(None);
    }

    let code = fresh_code()?;

    let waiting = Pending {
        code: code.clone(),
        expires: now + CONFIRM,
        version: preview.to.clone(),
        accepted: crate::upgrade::access_digest(&preview.widened),
    };

    pending.insert(confirmer(caller), waiting);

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
    let key = confirmer(caller);

    pending.retain(|_, waiting| waiting.expires > now);

    let waiting = match pending.get(&key) {
        Some(waiting) if waiting.code == code => pending.remove(&key),
        _ => None,
    };

    drop(pending);

    let Some(waiting) = waiting else {
        return Ok("That code is not valid or has expired.\nSend /update for a new one.".into());
    };

    let started = crate::now();
    let launched = crate::autoupdate::launch::requested(
        home,
        &waiting.version,
        caller.session,
        &waiting.accepted,
    );

    if let Err(error) = launched {
        warn!(%error, "The update a conversation asked for could not start.");

        return Ok(
            format!("Krabb could not start the update: {}", sentence(error.to_string())).into()
        );
    }

    info!(version = %waiting.version, session = caller.session, "Update started by command.");

    tokio::spawn(crate::autoupdate::follow(
        home.to_path_buf(),
        Arc::clone(host.sessions),
        caller.session.to_owned(),
        started,
    ));

    Ok(format!("Updating Krabb to {}. I'll write here when it's done.", waiting.version).into())
}

/// The update preview `krabb update --json` gives for HOME: it downloads and verifies the
/// newest release without installing it, as a person's preview in a terminal does.
#[cfg(not(test))]
async fn staged(home: &Path) -> Result<Preview, String> {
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
        .env_remove(krabb_process::AGENT)
        .envs(crate::home::child_variables(home))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);

    let output = tokio::time::timeout(PREVIEW, command.output())
        .await
        .map_err(|_| "the preview took too long".to_owned())?
        .map_err(|error| error.to_string())?;

    previewed(&output.stdout, &output.stderr)
}

/// The preview `krabb update --json` printed, or the error it gave, from STDOUT or STDERR.
pub(super) fn previewed(stdout: &[u8], stderr: &[u8]) -> Result<Preview, String> {
    let parsed =
        [stdout, stderr].into_iter().find_map(|bytes| serde_json::from_slice::<Value>(bytes).ok());

    match parsed {
        Some(value) if value["error"].is_string() => {
            Err(value["error"].as_str().unwrap_or_default().to_owned())
        }

        Some(value) => serde_json::from_value(value).map_err(|error| error.to_string()),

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
async fn staged(home: &Path) -> Result<Preview, String> {
    let preview = PREVIEWS.lock().unwrap().get(home).cloned();

    let value = preview.ok_or_else(|| "no preview".to_owned())?;

    previewed(value.to_string().as_bytes(), b"")
}
