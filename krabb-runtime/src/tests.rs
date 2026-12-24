// Some fixtures here serve only Unix tests.
#![cfg_attr(not(unix), allow(unused_imports, dead_code))]

mod krabbfile;

/// How long a test waits for an event before it fails. Coverage instrumentation and loaded CI
/// runners slow processes down many times over, so this only bounds a hang: every wait ends as
/// soon as its event happens, so a generous bound costs nothing when the code works.
pub(crate) const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(unix)]
mod git;

#[cfg(unix)]
mod commits;

#[cfg(unix)]
mod updates;

#[cfg(unix)]
#[cfg(unix)]
mod approvals;

#[cfg(unix)]
mod explanations;

#[cfg(unix)]
mod channels;

#[cfg(unix)]
mod tasks;

#[cfg(unix)]
mod isolation;

#[cfg(unix)]
mod visibility;

mod agents;
mod archives;
mod cli;
mod commands;
mod config;
mod context;
mod daemon;
mod delivery;
mod environment;
mod execution;
mod locks;
mod media;
mod memory;
mod messages;
mod plugins;
mod previews;
mod recovery;
mod scheduler;
mod schedules;
mod service;
mod status;
mod tools;
mod turns;
mod workspaces;

use super::{
    ARCHIVE_LIMIT, BANNER, BANNER_COLUMNS, Cancellation, Cli, Command, CommandSpec,
    CompletionShell, Config, DeliveryCli, DeliveryCommand, DoctorArgs, Fork, Id, InitArgs,
    KRABBFILE_VERSION, KrabbPlugin, Krabbfile, KrabbfileExport, KrabbfileImport, KrabbfileValidate,
    Live, Manifest, NAME, Name, Output, Plugins, Process, ServiceCommand, SessionCli,
    SessionCommand, SessionDelete, SessionModel, SessionNew, Sha256, Source, Stop, answer,
    append_memory_context, archive, archive_root, archive_url, assistant, banner, binary_at,
    canonical_source, changed, command_output_limited, commit_event, completion_name_from,
    daemon_lock, default_krabbfile_path, delivery_at, delivery_request, download, embedded,
    ensure_home, ensure_root, env_for, export_krabbfile_at, generate_completion,
    import_krabbfile_at, init_at, installed_at, isolate_at, krabbfile_output_path, local_session,
    memory_scope, memory_tools, model_content, plugin_binary, read_manifest, read_manifest_checked,
    reclaim_worktrees, recover_plugins, redact, resolve, restart_tool, revision, safe_archive,
    send_params, send_request, service_at, service_at_with, service_environment_from, service_name,
    service_path_value, service_text, session_at, turn_messages, update_at, validate_archive,
    verify_archive,
};

#[cfg(target_os = "macos")]
use super::{MACOS_SERVICE_LABEL, service_path};

#[cfg(windows)]
use super::daemon_executable;

use base64::Engine;
use clap::{CommandFactory, Parser, error::ErrorKind};

use krabb_core::types::{Capability, Content, Event, Message, ModelReply, Protocol, Request, Role};

use sha2::Digest;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[test]
fn hex_digest_preserves_lowercase_byte_encoding() {
    assert_eq!(super::hex_digest([0x00, 0x0a, 0xab, 0xff]), "000aabff");
}

pub(super) fn test_root(label: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |value| value.as_nanos());

    std::env::temp_dir().join(format!("krabb-{label}-{}-{nonce}-{sequence}", std::process::id()))
}

/// A configuration that names channel ID and nobody, so whoever writes there directly is heard.
#[cfg(unix)]
pub(super) fn configured(id: &str) -> BTreeMap<String, super::ChannelConfig> {
    let open = super::ChannelConfig { allow: Some(Vec::new()), ..Default::default() };

    BTreeMap::from([(id.into(), open)])
}

fn approval_finished(sessions: &Arc<Mutex<super::state::Store>>) -> bool {
    let Ok(store) = sessions.lock() else {
        return false;
    };

    let Some(session) = store.sessions.get("telegram-7") else {
        return false;
    };

    session.status == "idle"
        && session.messages.iter().any(|message| {
            message.content.iter().any(|content| {
                    matches!(content, Content::Text { text } if text == "The note was written.")
                })
        })
}

async fn registry(processes: impl IntoIterator<Item = Process>) -> Plugins {
    let plugins = Plugins::default();

    for process in processes {
        plugins.insert(Live::new(process)).await;
    }

    plugins
}

pub(super) async fn stop_registry(plugins: &Plugins) {
    for (_, plugin) in plugins.all().await {
        plugin.stop().await.unwrap();
    }
}

#[cfg(any(unix, windows))]
/// A plugin source folder for ID at VERSION whose binary answers the handshake.
#[cfg(unix)]
pub(super) fn plugin_source(root: &Path, id: &str, capability: &str, version: &str) -> PathBuf {
    let source = root.join("sources").join(id);

    fs::create_dir_all(source.join("bin")).unwrap();

    fs::write(
        source.join("krabb-plugin.toml"),
        format!(
            "id = '{id}'\nversion = '{version}'\n\
             protocol = {{ major = 0, minor = 1 }}\ncapabilities = ['{capability}']\n"
        ),
    )
    .unwrap();

    write_test_plugin(&source.join("bin").join(super::plugin_name(id)), id, capability, version);

    source
}

/// Rewrites the shell plugin at PATH to run PREFIX before it answers anything.
#[cfg(unix)]
pub(super) fn prefix_test_plugin(path: &Path, prefix: &str) {
    let script = fs::read_to_string(path).unwrap();

    fs::write(path, script.replacen("#!/bin/sh\n", &format!("#!/bin/sh\n{prefix}\n"), 1)).unwrap();
}

pub(super) fn write_test_plugin(path: &Path, id: &str, capability: &str, version: &str) {
    #[cfg(unix)]
        fs::write(
            path,
            format!(
                "#!/bin/sh\nwhile IFS= read -r line; do\ncase \"$line\" in\n*hello*) printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocol\":{{\"major\":0,\"minor\":1}},\"id\":\"{id}\",\"version\":\"{version}\",\"capabilities\":[\"{capability}\"]}}}}' ;;\n*shutdown*) printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"ok\":true}}}}'; exit 0 ;;\nesac\ndone\n"
            ),
        )
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[cfg(windows)]
    {
        let source = path.with_extension("rs");
        let source_code = r##"
use std::io::{BufRead, Write};

fn main() {
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let id = line
            .split_once("\"id\":")
            .and_then(|(_, rest)| rest.split(',').next())
            .unwrap_or("1");
        let response = if line.contains("\"method\":\"hello\"") {
            format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"protocol":{{"major":0,"minor":1}},"id":"__PLUGIN_ID__","version":"__PLUGIN_VERSION__","capabilities":["__PLUGIN_CAPABILITY__"]}}}}"#, id)
        } else if line.contains("\"method\":\"shutdown\"") {
            format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"ok":true}}}}"#, id)
        } else {
            continue;
        };
        println!("{response}");
        std::io::stdout().flush().unwrap();
        if line.contains("\"method\":\"shutdown\"") {
            break;
        }
    }
}
"##
            .replace("__PLUGIN_ID__", id)
            .replace("__PLUGIN_VERSION__", version)
            .replace("__PLUGIN_CAPABILITY__", capability);

        fs::write(&source, source_code).unwrap();

        let output = std::process::Command::new("rustc")
            .args(["--edition", "2024"])
            .arg(&source)
            .arg("-o")
            .arg(path)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "could not compile the Windows test plugin: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        fs::remove_file(source).unwrap();
    }
}
