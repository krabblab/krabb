//! Slash commands shared by every channel and client.
//!
//! Exact command text is recognized here; natural-language requests reach the same commands
//! through the model's `conversation` tool, so no keyword parsing happens in the host.

use crate::Capability;

/// Prefix that addresses Krabb on platforms that reserve short command names, such as Slack.
pub const ROOT: &str = "krabb";

/// Bound on command names offered to native menus; platforms reject longer ones.
pub const NAME_LIMIT: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Need {
    /// Always available.
    Nothing,
    /// Needs a loaded plugin with this capability.
    Capability(Capability),
}

/// Who may run a command, on top of what it needs loaded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    /// Every caller of the conversation.
    Anyone,
    /// Only local clients, never channel users.
    Local,
    /// Only chat channels, whose next message can carry a re-asked question.
    Channel,
    /// Only callers whose conversation allows tools.
    Tools,
    /// Only local clients and a channel's configured owner, for changes to every conversation.
    Owner,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Spec {
    pub name: &'static str,
    pub summary: &'static str,
    /// Every form a person can type, one per row, each with what it does.
    pub forms: &'static [(&'static str, &'static str)],
    pub need: Need,
    pub access: Access,
}

impl Spec {
    /// Whether channel menus may offer this command.
    pub fn channel(&self) -> bool {
        self.access != Access::Local
    }

    /// The arguments its forms take, for a menu's argument hint, within LIMIT bytes.
    pub fn arguments(&self, limit: usize) -> String {
        let prefix = format!("/{} ", self.name);

        let arguments = self
            .forms
            .iter()
            .filter_map(|(form, _)| form.strip_prefix(&prefix))
            .collect::<Vec<_>>()
            .join(", ");

        if arguments.len() <= limit {
            return arguments;
        }

        let mut kept = String::new();

        // Menus count bytes, so the ellipsis is ASCII and the cut never splits a character.
        for character in arguments.chars() {
            if kept.len() + character.len_utf8() + 3 > limit {
                break;
            }

            kept.push(character);
        }

        format!("{}...", kept.trim_end_matches([',', ' ']))
    }

    /// Whether the command takes long, such as waiting on the model or a download, so it must
    /// not hold up a reply being delivered.
    pub fn lengthy(&self) -> bool {
        matches!(self.name, "compact" | "hatch" | "update")
    }
}

pub const SPECS: &[Spec] = &[
    Spec {
        name: "help",
        summary: "Show the commands available here",
        forms: &[
            ("/help", "List the commands available here."),
            ("/help <command>", "Show how to use one command."),
        ],
        need: Need::Nothing,
        access: Access::Anyone,
    },
    Spec {
        name: "status",
        summary: "Show this conversation's model and activity",
        forms: &[("/status", "Show this conversation's model and activity.")],
        need: Need::Nothing,
        access: Access::Anyone,
    },
    Spec {
        name: "model",
        summary: "Show, list, or choose this conversation's model",
        forms: &[
            ("/model", "Show this conversation's model."),
            (
                "/model list [part]",
                "List the available models, or those with a part in their name.",
            ),
            ("/model <model>", "Switch to this model."),
        ],
        need: Need::Capability(Capability::Model),
        access: Access::Anyone,
    },
    Spec {
        name: "session",
        summary: "Start a new conversation, cancel a reply, or clear history",
        forms: &[
            ("/session", "Show this conversation's size and session commands."),
            ("/session new", "Start a new conversation."),
            ("/session cancel", "Cancel the current reply."),
            ("/session clear", "Delete this conversation's history."),
        ],
        need: Need::Nothing,
        access: Access::Anyone,
    },
    Spec {
        name: "again",
        summary: "Answer the latest question again when its reply used no tools",
        forms: &[("/again", "Answer the latest question again when its reply used no tools.")],
        need: Need::Capability(Capability::Model),
        access: Access::Channel,
    },
    Spec {
        name: "compact",
        summary: "Summarize older messages to free the model's context",
        forms: &[("/compact", "Summarize older messages to free the model's context.")],
        need: Need::Capability(Capability::Model),
        access: Access::Anyone,
    },
    Spec {
        name: "hatch",
        summary: "Change my name, personality, and writing style",
        forms: &[
            ("/hatch <what to change>", "Change my name, personality, or writing style."),
            ("/hatch undo", "Go back to my previous personality."),
        ],
        need: Need::Nothing,
        access: Access::Owner,
    },
    Spec {
        name: "task",
        summary: "List or control background tasks",
        forms: &[
            ("/task", "List background tasks."),
            ("/task pause <id>", "Pause a task."),
            ("/task resume <id>", "Resume a paused task."),
            ("/task cancel <id>", "Cancel a task."),
            ("/task approve <id>", "Approve a task's pending action."),
            ("/task deny <id>", "Deny a task's pending action."),
            ("/task steer <id> <instruction>", "Give a task new instructions."),
            ("/task defer <id> <time> <timezone>", "Run a task later."),
            ("/task extend <id> <minutes>", "Give a task more time."),
        ],
        need: Need::Nothing,
        access: Access::Anyone,
    },
    Spec {
        name: "workspace",
        summary: "Show where this conversation's files live",
        forms: &[("/workspace", "Show where this conversation's files live.")],
        need: Need::Nothing,
        access: Access::Anyone,
    },
    Spec {
        name: "approvals",
        summary: "List actions waiting for approval here",
        forms: &[("/approvals", "List actions waiting for approval here.")],
        need: Need::Nothing,
        access: Access::Anyone,
    },
    Spec {
        name: "access",
        summary: "Show or change what each role may do in this channel",
        forms: &[
            ("/access", "Show what each role may do here."),
            ("/access <role> <preset>", "Change what a role may do here."),
            ("/access <role> <preset> <admin level>", "Also set the role's administrator level."),
        ],
        need: Need::Nothing,
        access: Access::Owner,
    },
    Spec {
        name: "schedule",
        summary: "List scheduled work",
        forms: &[("/schedule", "List scheduled work.")],
        need: Need::Capability(Capability::Scheduler),
        access: Access::Local,
    },
    Spec {
        name: "memory",
        summary: "Search memories available here",
        forms: &[("/memory <query>", "Search memories available here.")],
        need: Need::Capability(Capability::Memory),
        access: Access::Tools,
    },
    Spec {
        name: "data",
        summary: "List saved databases and tables",
        forms: &[
            ("/data", "List saved databases."),
            ("/data <database>", "List a database's tables."),
        ],
        need: Need::Capability(Capability::Store),
        access: Access::Tools,
    },
    Spec {
        name: "update",
        summary: "Update Krabb to its newest release",
        forms: &[
            ("/update", "Show what the newest release changes."),
            ("/update <code>", "Install it, with the code the preview gave."),
        ],
        need: Need::Nothing,
        access: Access::Owner,
    },
    Spec {
        name: "plugin",
        summary: "List the active plugins",
        forms: &[("/plugin", "List the active plugins.")],
        need: Need::Nothing,
        access: Access::Anyone,
    },
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Invocation<'a> {
    pub spec: &'static Spec,
    pub arguments: &'a str,
    /// Name after `/krabb` that matched no command; answered with help.
    pub unknown: Option<&'a str>,
}

pub fn find(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|spec| spec.name.eq_ignore_ascii_case(name))
}

/// Recognizes `/name args` and `/krabb name args`.
///
/// Unknown `/words` stay ordinary text so paths and other slashes reach the model. A
/// `/name@bot` addressed form is left alone: only its channel knows which bot it names, so
/// that channel strips its own address before the host sees the text.
pub fn parse(text: &str) -> Option<Invocation<'_>> {
    let text = text.trim();
    let rest = text.strip_prefix('/').filter(|rest| !rest.starts_with(char::is_whitespace))?;
    let (name, arguments) = split(rest);

    if name.eq_ignore_ascii_case(ROOT) {
        let (token, arguments) = split(arguments);
        let help = find("help")?;

        if token.is_empty() {
            return Some(Invocation { spec: help, arguments: "", unknown: None });
        }

        return Some(match find(token) {
            Some(spec) => Invocation { spec, arguments, unknown: None },
            None => Invocation { spec: help, arguments: "", unknown: Some(token) },
        });
    }

    find(name).map(|spec| Invocation { spec, arguments, unknown: None })
}

fn split(text: &str) -> (&str, &str) {
    let text = text.trim();

    text.split_once(char::is_whitespace).map_or((text, ""), |(token, rest)| (token, rest.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_commands_are_recognized_with_the_krabb_prefix() {
        let status = parse("  /status  ").unwrap();

        assert_eq!((status.spec.name, status.arguments, status.unknown), ("status", "", None));
        assert_eq!(parse("/Model list").unwrap().arguments, "list");
        assert_eq!(parse("/model gpt-5 mini").unwrap().arguments, "gpt-5 mini");
        assert!(parse("/status@other_bot").is_none());

        let slack = parse("/krabb session new").unwrap();

        assert_eq!((slack.spec.name, slack.arguments), ("session", "new"));
        assert_eq!(parse("/krabb").unwrap().spec.name, "help");

        let unknown = parse("/krabb frobnicate now").unwrap();

        assert_eq!((unknown.spec.name, unknown.unknown), ("help", Some("frobnicate")));
    }

    #[test]
    fn other_text_and_unknown_slashes_stay_for_the_model() {
        for text in ["status", "/usr/bin/env", "/", "/statusx", "what is /status?", "", "/ status"]
        {
            assert!(parse(text).is_none(), "{text}");
        }
    }

    #[test]
    fn names_are_unique_lowercase_and_fit_native_menus() {
        let mut names = SPECS.iter().map(|spec| spec.name).collect::<Vec<_>>();

        names.sort_unstable();
        names.dedup();

        assert_eq!(names.len(), SPECS.len());

        let task = find("task").unwrap().arguments(40);

        assert_eq!(task, "pause <id>, resume <id>, cancel <id>...");
        assert_eq!(find("model").unwrap().arguments(100), "list [part], <model>");

        for spec in SPECS {
            assert!(spec.name.len() <= NAME_LIMIT && spec.name != ROOT);
            assert!(spec.name.bytes().all(|byte| byte.is_ascii_lowercase()));
            assert!(!spec.forms.is_empty() && spec.arguments(100).len() <= 100);

            for (form, description) in spec.forms {
                let bare = format!("/{}", spec.name);

                assert!(*form == bare || form.starts_with(&format!("{bare} ")), "{form}");
                assert!(!form.contains('|') && !description.is_empty(), "{form}");
            }

            assert!(!spec.summary.is_empty() && spec.summary.len() <= 100);
        }
    }
}
