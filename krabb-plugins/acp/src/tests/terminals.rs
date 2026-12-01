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
