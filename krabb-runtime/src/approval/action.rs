//! The exact action an approval shows, as code blocks that read like what runs: a command, a
//! patch, a file, or a tool's name with one argument on each line.

use super::facts;
use crate::*;

/// What the host itself records for a schedule or a background task. The fact line already
/// states the parts that grant anything.
const CAPTURED: [&str; 9] = [
    "destinations",
    "message_destination",
    "model",
    "origin",
    "private",
    "provider",
    "shell",
    "tools",
    "workspace",
];

/// The code blocks for the call of NAME with the arguments SHOWN. The arguments the person
/// must judge come first, and whatever else the call carries follows in its own block, so
/// text inside one can never pass for the other.
pub(crate) fn blocks(name: &str, shown: &Value) -> Vec<String> {
    let Some(mut rest) = shown.as_object().cloned() else {
        return vec![format!("{}\n{}", facts::visible(name), facts::visible(&shown.to_string()))];
    };

    drop_host_fields(name, &mut rest);

    let main = match name {
        "shell_run" => take(&mut rest, "command").map(|command| multiline(&command)),
        "git_run" => git(&mut rest),

        "file_write" | "file_patch" => {
            let text = take(&mut rest, "text").map(|text| multiline(&text));
            let path = (name == "file_write").then(|| lines(&rest)).filter(|path| !path.is_empty());

            // The path comes before the text it receives.
            if let Some(path) = path {
                return std::iter::once(path).chain(text.filter(|text| !text.is_empty())).collect();
            }

            text
        }

        _ => None,
    };

    let rest = lines(&rest);

    match main {
        Some(main) if rest.is_empty() => vec![main],
        Some(main) => vec![main, rest],
        None if rest.is_empty() => vec![facts::visible(name)],
        None => vec![format!("{}\n{rest}", facts::visible(name))],
    }
}

/// Leaves out who is asking and what the host captured, which the person never chose. Any
/// field this does not know stays visible.
fn drop_host_fields(name: &str, args: &mut serde_json::Map<String, Value>) {
    if name.starts_with("schedule_") && name != "schedule_propose" {
        args.remove("caller");
        args.remove("scheduler");
    }

    if args.get("page").is_some_and(Value::is_null) {
        args.remove("page");
    }

    if matches!(name, "schedule_propose" | routing::NAME)
        && let Some(context) = args.get_mut("context").and_then(Value::as_object_mut)
    {
        context.retain(|key, _| !CAPTURED.contains(&key.as_str()));

        if context.is_empty() {
            args.remove("context");
        }
    }
}

fn take(args: &mut serde_json::Map<String, Value>, key: &str) -> Option<String> {
    let text = args.get(key)?.as_str()?.to_owned();

    args.remove(key);
    Some(text)
}

/// The Git command its arguments make, with each word quoted when a shell would split it. A
/// word that needs escaping stays JSON, where no two arguments look the same.
fn git(args: &mut serde_json::Map<String, Value>) -> Option<String> {
    let words = args
        .get("args")?
        .as_array()?
        .iter()
        .map(|word| word.as_str().filter(|word| facts::visible(word) == *word).map(quoted))
        .collect::<Option<Vec<_>>>()?;

    args.remove("args");
    Some(facts::visible(
        &std::iter::once("git".to_owned()).chain(words).collect::<Vec<_>>().join(" "),
    ))
}

fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_./=:@,+%".contains(&byte));

    if plain { word.into() } else { facts::quoted(word) }
}

/// ARGS with one argument on each line.
fn lines(args: &serde_json::Map<String, Value>) -> String {
    args.iter()
        .map(|(key, value)| format!("{}: {}", facts::visible(key), shown(value)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// VALUE on one line. A string shows without quotes only when nothing in it needs escaping, so
/// no two values ever look the same.
fn shown(value: &Value) -> String {
    let encoded = value.to_string();

    let bare = value.as_str().filter(|text| {
        !text.is_empty()
            && encoded.len() == text.len() + 2
            && text.trim() == *text
            && serde_json::from_str::<Value>(text).is_err()
    });

    facts::visible(bare.unwrap_or(&encoded))
}

/// The most blank lines in a row an action shows, so none can push the rest out of sight.
const BLANKS: usize = 2;

/// TEXT with its own line breaks and tabs, and anything else a reader cannot see escaped. A
/// longer run of blank lines shows as its count.
fn multiline(text: &str) -> String {
    let mut shown = Vec::new();
    let mut blanks = Vec::new();

    for line in text.split('\n') {
        let line = line.split('\t').map(facts::visible).collect::<Vec<_>>().join("\t");

        if line.trim().is_empty() {
            blanks.push(line);
        } else {
            settle(&mut shown, &mut blanks);
            shown.push(line);
        }
    }

    settle(&mut shown, &mut blanks);
    shown.join("\n")
}

fn settle(shown: &mut Vec<String>, blanks: &mut Vec<String>) {
    if blanks.len() > BLANKS {
        shown.push(format!("[{} blank lines]", blanks.len()));
        blanks.clear();
    }

    shown.append(blanks);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_action_reads_like_what_runs() {
        assert_eq!(blocks("shell_run", &json!({"command": "rm -rf build"})), ["rm -rf build"]);

        assert_eq!(
            blocks("shell_run", &json!({"command": "cd a\nmake", "timeout": 5})),
            ["cd a\nmake", "timeout: 5"]
        );

        assert_eq!(
            blocks("git_run", &json!({"args": ["commit", "-m", "it's done"]})),
            [r"git commit -m 'it'\''s done'"]
        );

        assert_eq!(
            blocks("file_write", &json!({"path": "a.txt", "text": "one\n\ttwo\n"})),
            ["path: a.txt", "one\n\ttwo\n"]
        );

        assert_eq!(
            blocks("file_patch", &json!({"text": "--- a\n+++ b", "workspace": "/w"})),
            ["--- a\n+++ b", "workspace: /w"]
        );

        assert_eq!(blocks("file_read", &json!({})), ["file_read"]);
    }

    #[test]
    fn a_schedule_control_shows_only_what_the_person_chose() {
        let args = json!({
            "id": "squishy-ferret", "page": null, "scheduler": "scheduler",
            "caller": {"channel": "telegram", "chat": "7", "session": "telegram-7"}
        });

        assert_eq!(blocks("schedule_run", &args), ["schedule_run\nid: squishy-ferret"]);

        let proposal = json!({
            "instruction": "Read the news.",
            "context": {"tools": true, "shell": false, "origin": {"chat": "7"}, "surprise": 1}
        });

        assert_eq!(
            blocks("schedule_propose", &proposal),
            ["schedule_propose\ncontext: {\"surprise\":1}\ninstruction: Read the news."]
        );

        // A plugin's own argument of the same name is not the host's.

        assert_eq!(blocks("custom", &json!({"caller": "me"})), ["custom\ncaller: me"]);
    }

    #[test]
    fn no_value_can_pass_for_another_or_add_a_line() {
        let line = |value: Value| blocks("custom", &json!({"value": value}))[0].clone();

        assert_eq!(line(json!("plain words")), "custom\nvalue: plain words");
        assert_eq!(line(json!("a\nother: b")), "custom\nvalue: \"a\\nother: b\"");
        assert_eq!(line(json!("a\\nother: b")), "custom\nvalue: \"a\\\\nother: b\"");
        assert_eq!(line(json!(true)), "custom\nvalue: true");
        assert_eq!(line(json!("true")), "custom\nvalue: \"true\"");
        assert_eq!(line(json!("")), "custom\nvalue: \"\"");
        assert_eq!(line(json!("a\u{202e}b")), "custom\nvalue: a\\u{202e}b");

        assert_eq!(
            blocks("shell_run", &json!({"command": "ls\r\u{1b}[2J"})),
            ["ls\\r\\u{001b}[2J"]
        );

        assert_eq!(
            blocks("shell_run", &json!({"command": format!("ls{}rm -rf ~", "\n \n".repeat(50))})),
            ["ls\n[99 blank lines]\nrm -rf ~"]
        );

        assert_eq!(
            blocks("git_run", &json!({"args": ["commit", "-m", "a\nb"]})),
            [r#"git_run
args: ["commit","-m","a\nb"]"#]
        );
    }
}
