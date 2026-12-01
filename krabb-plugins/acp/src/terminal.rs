//! ACP terminals backed by Krabb's shell tool.
//!
//! A command runs to completion through `host/tool` `shell_run` when the agent creates the
//! terminal, so the shell stays disabled by default and asks for approval like any other
//! shell command. The other terminal methods answer from the kept result.

use krabb_core::plugin::Emitter;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

/// How many finished terminals an agent may hold before it releases one.
const KEPT: usize = 16;

pub(crate) struct Terminals {
    kept: BTreeMap<String, Finished>,
    created: u64,
}

#[derive(Debug)]
pub(crate) struct Finished {
    pub(crate) output: String,
    pub(crate) truncated: bool,
    pub(crate) code: Option<i64>,
}

impl Terminals {
    pub(crate) fn new() -> Self {
        Self { kept: BTreeMap::new(), created: 0 }
    }

    pub(crate) async fn call(
        &mut self,
        method: &str,
        params: &Value,
        workspace: &Path,
        emitter: &Emitter,
    ) -> krabb_core::Result<Value> {
        if method == "terminal/create" {
            return self.create(params, workspace, emitter).await;
        }

        let id = params["terminalId"].as_str().ok_or_else(|| {
            krabb_core::Error::Denied(
                "An ACP terminal ID is required. Pass the terminalId from terminal/create.".into(),
            )
        })?;

        if method == "terminal/release" {
            return self.kept.remove(id).map(|_| json!({})).ok_or_else(unknown);
        }

        let finished = self.kept.get(id).ok_or_else(unknown)?;
        let status = json!({"exitCode": finished.code, "signal": null});

        match method {
            "terminal/output" => Ok(json!({
                "output": finished.output,
                "truncated": finished.truncated,
                "exitStatus": status
            })),

            "terminal/wait_for_exit" => Ok(status),
            "terminal/kill" => Ok(json!({})),

            _ => Err(krabb_core::Error::Denied(format!(
                "Krabb does not support {method}. Use an ACP v1 terminal method."
            ))),
        }
    }

    async fn create(
        &mut self,
        params: &Value,
        workspace: &Path,
        emitter: &Emitter,
    ) -> krabb_core::Result<Value> {
        if self.kept.len() >= KEPT {
            return Err(krabb_core::Error::Limit(format!(
                "An ACP agent may keep {KEPT} terminals. Release one before creating another."
            )));
        }

        let line = command_line(params, workspace, cfg!(windows))?;

        let response = emitter
            .call(
                "host/tool",
                json!({"name": "shell_run", "args": {"command": line}, "workspace": workspace}),
            )
            .await?;

        if let Some(error) = response.error {
            return Err(krabb_core::Error::Denied(error.message));
        }

        let limit = params["outputByteLimit"].as_u64().map(|limit| limit as usize);
        let finished = finished(&response.result.unwrap_or(Value::Null), limit);

        self.created += 1;

        let id = format!("terminal-{}", self.created);

        self.kept.insert(id.clone(), finished);

        Ok(json!({"terminalId": id}))
    }
}

fn unknown() -> krabb_core::Error {
    krabb_core::Error::Denied(
        "The ACP terminal is unknown or already released. Create a new terminal.".into(),
    )
}

/// The shell tool's result as a terminal: stdout then stderr, keeping the end when the agent
/// set a byte limit, as ACP asks.
pub(crate) fn finished(result: &Value, limit: Option<usize>) -> Finished {
    let mut output = result["stdout"].as_str().unwrap_or_default().to_owned();

    output.push_str(result["stderr"].as_str().unwrap_or_default());

    let mut truncated = result["truncated"] == true;

    if let Some(limit) = limit
        && output.len() > limit
    {
        let mut start = output.len() - limit;

        while !output.is_char_boundary(start) {
            start += 1;
        }

        output.drain(..start);
        truncated = true;
    }

    Finished { output, truncated, code: result["status"].as_i64() }
}

/// The shell line for an ACP terminal request. A command without arguments is shell text, as
/// agents send it; with arguments, every part is quoted so it reaches the program as one word.
pub(crate) fn command_line(
    params: &Value,
    workspace: &Path,
    windows: bool,
) -> krabb_core::Result<String> {
    let command = params["command"]
        .as_str()
        .filter(|command| !command.trim().is_empty())
        .ok_or_else(|| {
            krabb_core::Error::Denied(
                "An ACP terminal command is required. Send the program in command.".into(),
            )
        })?;

    // The shell tool takes no environment, and dropping one silently would run a different
    // command than the agent asked for.
    if params["env"].as_array().is_some_and(|env| !env.is_empty()) {
        return Err(krabb_core::Error::Denied(
            "Krabb terminals do not take environment variables. Set them in the command.".into(),
        ));
    }

    let args = match &params["args"] {
        Value::Null => Vec::new(),

        Value::Array(args) => args
            .iter()
            .map(|arg| {
                arg.as_str().ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "ACP terminal arguments must be strings. Send args as a string array."
                            .into(),
                    )
                })
            })
            .collect::<krabb_core::Result<Vec<_>>>()?,

        _ => {
            return Err(krabb_core::Error::Denied(
                "ACP terminal arguments must be an array. Send args as a string array.".into(),
            ));
        }
    };

    let mut line = if args.is_empty() {
        command.to_owned()
    } else {
        std::iter::once(command)
            .chain(args)
            .enumerate()
            .map(|(index, part)| {
                // cmd does not recognize a quoted builtin such as `dir` or `echo`.
                if index == 0 && windows && plain(part) {
                    Ok(part.to_owned())
                } else {
                    quote(part, windows)
                }
            })
            .collect::<krabb_core::Result<Vec<_>>>()?
            .join(" ")
    };

    if let Some(directory) = params["cwd"].as_str() {
        let relative = crate::workspace_relative(directory, workspace)?;

        // Exiting when `cd` fails keeps every later command of shell text out of the root.
        if !relative.is_empty() {
            // A leading `./` keeps a directory named `-` from meaning the previous one.
            let relative = if windows { relative } else { format!("./{relative}") };

            let directory = quote(&relative, windows)?;

            line = if windows {
                format!("cd /d {directory} || exit /b 1 & {line}")
            } else {
                format!("cd {directory} || exit 1; {line}")
            };
        }
    }

    Ok(line)
}

/// A program word cmd reads as one word without quotes. A `/` would end it, as in `dir/w`.
fn plain(part: &str) -> bool {
    !part.is_empty()
        && part.chars().all(|character| {
            character.is_alphanumeric() || matches!(character, '.' | '_' | '-' | ':' | '\\')
        })
}

fn quote(part: &str, windows: bool) -> krabb_core::Result<String> {
    if part.chars().any(char::is_control) {
        return Err(krabb_core::Error::Denied(
            "ACP terminal arguments must not contain control characters. Remove them.".into(),
        ));
    }

    if !windows {
        return Ok(format!("'{}'", part.replace('\'', r"'\''")));
    }

    // cmd expands `%` and, with delayed expansion, `!`, and ends a quoted word at `"`,
    // whatever escapes precede them.
    if part.contains(['"', '%', '!']) {
        return Err(krabb_core::Error::Denied(
            "On Windows, ACP terminal arguments must not contain \", %, or !. Send the command \
             as shell text instead."
                .into(),
        ));
    }

    // A trailing backslash would escape the closing quote for the program's argument parser.
    let trailing = part.len() - part.trim_end_matches('\\').len();

    Ok(format!("\"{part}{}\"", "\\".repeat(trailing)))
}
