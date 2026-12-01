use crate::terminal::{command_line, finished};
use serde_json::json;
use std::path::PathBuf;

fn workspace() -> PathBuf {
    std::env::temp_dir().join("work").join("project")
}

fn line(params: serde_json::Value, windows: bool) -> krabb_core::Result<String> {
    command_line(&params, &workspace(), windows)
}

#[test]
fn shell_text_without_arguments_runs_as_sent() {
    assert_eq!(line(json!({"command": "cargo test | tail"}), false).unwrap(), "cargo test | tail");
}

#[test]
fn arguments_reach_the_program_as_single_words() {
    let params = json!({"command": "grep", "args": ["it's", "$HOME; rm -rf /"]});

    assert_eq!(line(params.clone(), false).unwrap(), r#"'grep' 'it'\''s' '$HOME; rm -rf /'"#);
    assert_eq!(line(params, true).unwrap(), r#"grep "it's" "$HOME; rm -rf /""#);

    let trailing = json!({"command": "dir", "args": [r"C:\temp\"]});

    assert_eq!(line(trailing, true).unwrap(), r#"dir "C:\temp\\""#);

    let spaced = json!({"command": r"C:\Program Files\x.exe", "args": ["a"]});

    assert_eq!(line(spaced, true).unwrap(), r#""C:\Program Files\x.exe" "a""#);

    let operator = json!({"command": "a&b", "args": ["x"]});

    assert_eq!(line(operator, true).unwrap(), r#""a&b" "x""#);

    let slashed = json!({"command": "./node_modules/.bin/eslint", "args": ["src"]});

    assert_eq!(line(slashed, true).unwrap(), r#""./node_modules/.bin/eslint" "src""#);
    assert!(line(json!({"command": "%COMSPEC%", "args": ["x"]}), true).is_err());
}

#[test]
fn unsafe_windows_arguments_and_control_characters_are_refused() {
    for arg in ["say \"hi\"", "%PATH%", "!PATH!"] {
        assert!(line(json!({"command": "echo", "args": [arg]}), true).is_err());
    }

    assert!(line(json!({"command": "echo", "args": ["a\nb"]}), false).is_err());
    assert!(line(json!({"command": "echo", "args": [1]}), false).is_err());
    assert!(line(json!({"command": "echo", "args": "a"}), false).is_err());
    assert!(line(json!({"command": " "}), false).is_err());
}

#[test]
fn an_environment_is_refused_rather_than_dropped() {
    let params = json!({"command": "make", "env": [{"name": "CI", "value": "1"}]});

    assert!(line(params, false).unwrap_err().to_string().contains("environment"));
    assert_eq!(line(json!({"command": "make", "env": []}), false).unwrap(), "make");
}

#[test]
fn a_working_directory_stays_inside_the_workspace() {
    let inside = workspace().join("src");
    let root = workspace();
    let outside = std::env::temp_dir().join("elsewhere");

    let at = |cwd: &PathBuf| json!({"command": "ls", "cwd": cwd.to_str().unwrap()});

    assert_eq!(line(at(&inside), false).unwrap(), "cd './src' || exit 1; ls");
    assert_eq!(line(at(&inside), true).unwrap(), "cd /d \"src\" || exit /b 1 & ls");
    assert_eq!(line(at(&root), false).unwrap(), "ls");
    assert!(line(at(&outside), false).is_err());
}

#[test]
fn output_keeps_the_end_within_the_agent_limit() {
    let result = json!({"status": 2, "stdout": "ab", "stderr": "cé", "truncated": false});

    let whole = finished(&result, None);

    assert_eq!((whole.output.as_str(), whole.truncated, whole.code), ("abcé", false, Some(2)));

    let cut = finished(&result, Some(3));

    assert_eq!((cut.output.as_str(), cut.truncated), ("cé", true));

    // One byte from the end falls inside `é`, so the cut moves forward to a boundary.
    let inside = finished(&result, Some(1));

    assert_eq!((inside.output.as_str(), inside.truncated), ("", true));

    let killed = finished(&json!({"status": null, "stdout": "", "truncated": true}), None);

    assert_eq!((killed.code, killed.truncated), (None, true));
}

fn shell(
    result: serde_json::Value,
) -> impl FnMut(&str, &serde_json::Value) -> krabb_test::host::Answer {
    move |method, params| {
        assert_eq!(method, "host/tool");
        assert_eq!(params["name"], "shell_run");

        Ok(result.clone())
    }
}

#[tokio::test]
async fn a_finished_command_answers_every_terminal_method_until_released() {
    let emitter = krabb_test::host::emitter(
        crate::hello(),
        shell(json!({"status": 3, "stdout": "out", "stderr": "err"})),
    )
    .await;

    let mut terminals = crate::terminal::Terminals::new();
    let root = workspace();

    let created = terminals
        .call("terminal/create", &json!({"command": "make", "outputByteLimit": 4}), &root, &emitter)
        .await
        .unwrap();

    let id = json!({"terminalId": created["terminalId"]});

    let output = terminals.call("terminal/output", &id, &root, &emitter).await.unwrap();

    assert_eq!(
        output,
        json!({"output": "terr", "truncated": true, "exitStatus": {"exitCode": 3, "signal": null}})
    );

    let exited = terminals.call("terminal/wait_for_exit", &id, &root, &emitter).await.unwrap();

    assert_eq!(exited, json!({"exitCode": 3, "signal": null}));
    assert_eq!(terminals.call("terminal/kill", &id, &root, &emitter).await.unwrap(), json!({}));
    assert_eq!(terminals.call("terminal/release", &id, &root, &emitter).await.unwrap(), json!({}));

    for method in ["terminal/output", "terminal/release"] {
        assert!(terminals.call(method, &id, &root, &emitter).await.is_err());
    }

    assert!(terminals.call("terminal/output", &json!({}), &root, &emitter).await.is_err());

    let unknown = json!({"terminalId": "x"});
    let other = terminals.call("terminal/resize", &unknown, &root, &emitter).await;

    assert!(other.is_err());
}

#[tokio::test]
async fn an_agent_keeps_at_most_sixteen_terminals() {
    let emitter =
        krabb_test::host::emitter(crate::hello(), shell(json!({"status": 0, "stdout": ""}))).await;

    let mut terminals = crate::terminal::Terminals::new();
    let params = json!({"command": "true"});

    for _ in 0..16 {
        terminals.call("terminal/create", &params, &workspace(), &emitter).await.unwrap();
    }

    let error = terminals.call("terminal/create", &params, &workspace(), &emitter).await;

    assert!(error.unwrap_err().to_string().contains("Release one"));
}

#[tokio::test]
async fn a_refused_shell_command_is_the_agents_error() {
    let emitter = krabb_test::host::emitter(crate::hello(), |_, _| {
        Err((-32000, "Krabb approval blocked the tool.".into()))
    })
    .await;

    let mut terminals = crate::terminal::Terminals::new();

    let error = terminals
        .call("terminal/create", &json!({"command": "rm -rf build"}), &workspace(), &emitter)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("approval blocked"));
}
