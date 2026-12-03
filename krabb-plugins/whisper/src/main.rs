#![forbid(unsafe_code)]

#[cfg(not(test))]
use krabb_core::plugin::serve_with;

#[cfg(test)]
use krabb_log as _;

use krabb_core::{
    policy::Policy,
    types::{Capability, Hello, Protocol, Request, Response},
};

use serde_json::json;

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    time::{Duration, timeout},
};

const FRAME_HEADROOM: usize = 64 * 1024;
const OUTPUT_LIMIT: usize = (krabb_core::jsonl::MAX - FRAME_HEADROOM) / 2;
const COMMAND_LIMIT: Duration = Duration::from_secs(120);
const ERROR_LIMIT: usize = 4 * 1024;
const ARGUMENT_COUNT: usize = 64;
const ARGUMENT_LIMIT: usize = 1024;

/// What a person checks when the configured command fails.
const CHECK: &str =
    "Check KRABB_WHISPER_COMMAND and KRABB_WHISPER_ARGS by running them on the audio file.";

/// Where the audio file goes among the configured arguments.
const INPUT: &str = "{input}";

/// Windows gives the main thread 1 MiB of stack, which the plugin's futures outgrow, so they
/// run on a worker thread with room to spare, as the tools plugin does.
#[cfg(not(test))]
fn main() -> std::process::ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,

        Err(error) => {
            eprintln!("Could not start the whisper plugin runtime: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };

    runtime.block_on(async {
        match tokio::spawn(krabb_log::run_plugin("whisper", plugin_main())).await {
            Ok(code) => code,

            Err(error) => {
                eprintln!("The whisper plugin task failed: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    })
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    let root = media_root();

    let policy = Policy { root, ..Policy::default() };

    serve_with(hello(), move |request| {
        let policy = policy.clone();
        async move { call(&policy, request).await }
    })
    .await
}

#[cfg(not(test))]
fn media_root() -> Option<std::path::PathBuf> {
    std::env::var_os("KRABB_MEDIA")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("KRABB_HOME").filter(|value| !value.is_empty()).map(|home| {
                krabb_file::location(std::path::Path::new(&home), "data/media", "media")
            })
        })
}

async fn call(policy: &Policy, request: Request) -> krabb_core::Result<Option<Response>> {
    let command = std::env::var("KRABB_WHISPER_COMMAND").ok();

    let arguments = std::env::var("KRABB_WHISPER_ARGS").ok();

    if let Request::Call { id, method, params, .. } = &request
        && method == "retained"
    {
        let home =
            std::env::var_os("KRABB_HOME").map(std::path::PathBuf::from).ok_or_else(|| {
                krabb_core::Error::Denied("KRABB_HOME is required for retained speech.".into())
            })?;
        let workspace = params["workspace"].as_str().ok_or_else(|| {
            krabb_core::Error::Denied("Retained speech requires a workspace.".into())
        })?;
        let workspace = std::fs::canonicalize(workspace)?;
        let owner: krabb_core::scope::Principal =
            serde_json::from_value(params["owner"].clone())
                .map_err(|_| krabb_core::Error::Denied("Invalid speech owner.".into()))?;
        let owner = String::from(owner);
        let media =
            krabb_file::directory(&workspace, &std::path::Path::new("attachments").join(&owner))?;
        let policy = Policy { root: Some(media), ..Policy::default() };
        let path = params["path"]
            .as_str()
            .ok_or_else(|| krabb_core::Error::Denied("Retained speech requires a path.".into()))?;
        let path = policy.path(path)?;
        let relative = path
            .strip_prefix(&workspace)
            .map_err(|_| krabb_core::Error::Denied("Speech leaves workspace.".into()))?;

        if krabb_file::Ownership::open(&home, &workspace)?.owner(relative) != Some(owner.as_str()) {
            return Err(krabb_core::Error::Denied(
                "Speech ownership does not match this integration.".into(),
            ));
        }

        return call_at(
            &policy,
            Request::call(*id, "transcribe", json!({"path":path})),
            command.as_deref(),
            arguments.as_deref(),
        )
        .await;
    }

    if let Request::Call { id, method, params, .. } = &request
        && method == "scoped"
    {
        let workspace = params["workspace"].as_str().ok_or_else(|| {
            krabb_core::Error::Denied("Scoped speech requires a workspace.".into())
        })?;

        if params["method"] != "transcribe" {
            return Err(krabb_core::Error::Denied("Unsupported scoped speech operation.".into()));
        }

        let root =
            std::env::var_os("KRABB_HOME").map(std::path::PathBuf::from).ok_or_else(|| {
                krabb_core::Error::Denied("KRABB_HOME is required for scoped speech.".into())
            })?;
        krabb_file::workspace_state(&root, std::path::Path::new(workspace))?;
        let media = krabb_file::confined(
            &root,
            std::path::Path::new(workspace),
            std::path::Path::new("attachments"),
        )?;
        let policy = Policy { root: Some(media), ..Policy::default() };
        return call_at(
            &policy,
            Request::call(*id, "transcribe", params["params"].clone()),
            command.as_deref(),
            arguments.as_deref(),
        )
        .await;
    }

    call_at(policy, request, command.as_deref(), arguments.as_deref()).await
}

async fn call_at(
    policy: &Policy,
    request: Request,
    command: Option<&str>,
    arguments: Option<&str>,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    if method != "transcribe" {
        return Ok(None);
    }

    let path = params["path"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("transcribe.path is required.".into()))?;

    let path = policy.path(path)?;

    let command = command.filter(|command| !command.trim().is_empty()).ok_or_else(|| {
        krabb_core::Error::Denied(
            "No Whisper command is configured.\n\
                 Set KRABB_WHISPER_COMMAND to a local Whisper executable, then try again."
                .into(),
        )
    })?;

    // A Python install leaves `whisper` as a script launcher, which a bare name may not start.
    let mut process = Command::new(krabb_process::program(command));

    process.args(command_arguments(arguments, &path)?);

    let output = capture(process).await.map_err(|error| {
        krabb_core::Error::Denied(format!("Whisper could not run because {error}.\n{CHECK}"))
    })?;

    if !output.status.success() {
        return Err(krabb_core::Error::Denied(format!(
            "Whisper failed: {}\n{CHECK}",
            clip(&String::from_utf8_lossy(&output.stderr), ERROR_LIMIT)
        )));
    }

    let text = clip(&String::from_utf8_lossy(&output.stdout), OUTPUT_LIMIT);

    if text.is_empty() {
        return Err(krabb_core::Error::Denied(
            "Whisper returned no text.\n\
             Check that the command prints the transcript to standard output, then try again."
                .into(),
        ));
    }

    let response = Response::ok(id, json!({"text": text}));

    if serde_json::to_vec(&response)?.len().saturating_add(1) > krabb_core::jsonl::MAX {
        return Err(krabb_core::Error::Denied(
            "Whisper response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(Some(response))
}

/// The arguments for the command: ARGUMENTS as a JSON array of strings with `{input}` standing
/// for the audio file at PATH, or the path alone when none are configured.
fn command_arguments(
    arguments: Option<&str>,
    path: &std::path::Path,
) -> krabb_core::Result<Vec<std::ffi::OsString>> {
    let Some(arguments) = arguments.filter(|arguments| !arguments.trim().is_empty()) else {
        return Ok(vec![path.as_os_str().to_owned()]);
    };

    let invalid = || {
        krabb_core::Error::Denied(format!(
            "KRABB_WHISPER_ARGS must be a JSON array of at most {ARGUMENT_COUNT} strings of \
             at most {ARGUMENT_LIMIT} bytes, one of them holding {INPUT}.\n\
             Set it like [\"-f\", \"{INPUT}\"], then try again."
        ))
    };

    let arguments = serde_json::from_str::<Vec<String>>(arguments).map_err(|_| invalid())?;

    let fits = arguments.len() <= ARGUMENT_COUNT
        && arguments.iter().all(|argument| argument.len() <= ARGUMENT_LIMIT);

    // Without the placeholder the command would never see the audio it is asked about.
    if !fits || !arguments.iter().any(|argument| argument.contains(INPUT)) {
        return Err(invalid());
    }

    arguments
        .into_iter()
        .map(|argument| {
            if argument == INPUT {
                return Ok(path.as_os_str().to_owned());
            }

            if !argument.contains(INPUT) {
                return Ok(argument.into());
            }

            // Inside a longer argument the path is joined as text, which it must then be.
            let text = path.to_str().ok_or_else(|| {
                krabb_core::Error::Denied(
                    "The audio path is not valid text, so it cannot join a longer argument.\n\
                     Pass {input} as an argument of its own in KRABB_WHISPER_ARGS."
                        .into(),
                )
            })?;

            Ok(argument.replace(INPUT, text).into())
        })
        .collect()
}

fn clip(value: &str, limit: usize) -> String {
    let mut clipped = value.trim().to_owned();

    if clipped.len() <= limit {
        return clipped;
    }

    let mut end = limit.saturating_sub(3).min(clipped.len());

    while !clipped.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }

    clipped.truncate(end);
    clipped.push('…');
    clipped
}

async fn capture(mut command: Command) -> std::io::Result<std::process::Output> {
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = command.spawn()?;

    let stdout = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stdout.")
    })?;

    let stderr = child.stderr.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stderr.")
    })?;

    let result = timeout(COMMAND_LIMIT, async {
        let stdout = limited(stdout);
        let stderr = limited(stderr);
        let status = child.wait();
        let (stdout, stderr, status) = tokio::try_join!(stdout, stderr, status)?;
        Ok::<_, std::io::Error>(std::process::Output { status, stdout, stderr })
    })
    .await;

    match result {
        Ok(Ok(output)) => Ok(output),

        Ok(Err(error)) => {
            stop(&mut child).await;
            Err(error)
        }

        Err(_) => {
            stop(&mut child).await;

            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Process exceeded the execution time limit.",
            ))
        }
    }
}

async fn limited<R: AsyncRead + Unpin>(mut input: R) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();

    let mut buffer = [0_u8; 16 * 1024];

    loop {
        let count = input.read(&mut buffer).await?;

        if count == 0 {
            return Ok(bytes);
        }

        if count > OUTPUT_LIMIT.saturating_sub(bytes.len()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                "Process output exceeds the size limit.",
            ));
        }

        bytes.extend_from_slice(&buffer[..count]);
    }
}

async fn stop(child: &mut Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

fn hello() -> Hello {
    Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: "whisper".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities: vec![Capability::Speech],
        commands: vec![],
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    mod lifecycle;

    use super::{call, call_at, hello};

    use krabb_core::{policy::Policy, types::Request};
    use serde_json::json;

    #[test]
    fn describes_speech_capability() {
        let hello = hello();

        assert_eq!(hello.id, "whisper");
        assert_eq!(hello.capabilities, vec![krabb_core::types::Capability::Speech]);
    }

    #[tokio::test]
    async fn validates_transcription_requests() {
        let policy = Policy::default();

        assert!(call(&policy, Request::call(1, "unknown", json!({}))).await.unwrap().is_none());
        assert!(call(&policy, Request::call(2, "transcribe", json!({}))).await.is_err());

        assert!(
            call_at(&policy, Request::call(3, "transcribe", json!({"path": "voice"})), None, None)
                .await
                .is_err()
        );
    }

    pub(super) fn write_transcriber(
        path: &std::path::Path,
        output: &str,
        error: &str,
        status: i32,
    ) {
        let source = path.with_extension("rs");

        let source_code = format!(
            "fn main() {{ print!({output:?}); eprint!({error:?}); std::process::exit({status}); }}"
        );

        std::fs::write(&source, source_code).unwrap();

        let result = std::process::Command::new("rustc")
            .args(["--edition", "2024"])
            .arg(&source)
            .arg("-o")
            .arg(path)
            .output()
            .unwrap();

        assert!(
            result.status.success(),
            "could not compile the transcriber fixture: {}",
            String::from_utf8_lossy(&result.stderr)
        );

        std::fs::remove_file(source).unwrap();
    }

    #[tokio::test]
    async fn runs_a_local_transcriber() {
        let root = std::env::temp_dir().join(format!("krabb-whisper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("voice"), b"audio").unwrap();

        let extension = if cfg!(windows) { "exe" } else { "" };

        let script = root.join(format!("transcriber.{extension}"));

        write_transcriber(&script, "hello from whisper\n", "", 0);

        let policy = Policy { root: Some(root.clone()), ..Policy::default() };

        let reply = call_at(
            &policy,
            Request::call(1, "transcribe", json!({"path": "voice"})),
            script.to_str(),
            None,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(reply.result.unwrap()["text"], "hello from whisper");

        let empty = root.join(format!("empty.{extension}"));

        write_transcriber(&empty, "", "", 0);

        assert!(
            call_at(
                &policy,
                Request::call(2, "transcribe", json!({"path": "voice"})),
                empty.to_str(),
                None
            )
            .await
            .is_err()
        );

        let failed = root.join(format!("failed.{extension}"));

        write_transcriber(&failed, "", "nope\n", 1);

        assert!(
            call_at(
                &policy,
                Request::call(3, "transcribe", json!({"path": "voice"})),
                failed.to_str(),
                None
            )
            .await
            .is_err()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn places_the_audio_among_configured_arguments() {
        let path = std::path::Path::new("/media/voice.wav");

        let plain = super::command_arguments(None, path).unwrap();

        assert_eq!(plain, ["/media/voice.wav"]);

        let configured = super::command_arguments(
            Some(r#"["-m", "/models/tiny.bin", "-f", "{input}", "--output={input}.txt"]"#),
            path,
        )
        .unwrap();

        assert_eq!(
            configured,
            ["-m", "/models/tiny.bin", "-f", "/media/voice.wav", "--output=/media/voice.wav.txt"]
        );

        let refused =
            [r#"["-m", "/models/tiny.bin"]"#, r#""{input}""#, r#"[1, "{input}"]"#, "not json"];

        for arguments in refused {
            assert!(super::command_arguments(Some(arguments), path).is_err(), "{arguments}");
        }

        let many = serde_json::to_string(&vec!["{input}"; 65]).unwrap();

        assert!(super::command_arguments(Some(&many), path).is_err());

        let long = serde_json::to_string(&["{input}".to_owned(), "x".repeat(1025)]).unwrap();

        assert!(super::command_arguments(Some(&long), path).is_err());
    }

    #[tokio::test]
    async fn bounds_transcriber_output() {
        let error = super::limited(tokio::io::repeat(b'o')).await.unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
    }
}

#[cfg(test)]
mod isolation;
