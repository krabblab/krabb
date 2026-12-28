//! Builds the model context a turn starts from: the charter, runtime facts, and home files.

use super::*;

pub(crate) fn turn_messages(
    session: &str,
    config: &Config,
    home_root: &Path,
    history: Vec<Message>,
) -> Vec<Message> {
    let mut messages = vec![charter(session, config), runtime_context(session, config)];

    messages.extend(context_at(session, &home_root.join("data/system")));
    messages.extend(history);
    messages
}

/// Krabb's built-in charter. It is compiled in, so personalizing KRAB.md or KLAW.md cannot
/// remove it; host policy still enforces every permission in code. What an owner adds comes after
/// it, for the same reason.
pub(super) fn charter(session: &str, config: &Config) -> Message {
    Message {
        id: format!("{}charter", state::SYSTEM_CONTEXT),
        session: session.into(),
        role: Role::System,
        sender: None,
        content: vec![Content::Text { text: config.prompts.charter(templates::CHARTER) }],
    }
}

/// Describes the running host from its own constants, so the model can explain Krabb accurately.
pub(crate) fn runtime_context(session: &str, config: &Config) -> Message {
    let commands = krabb_core::slash::SPECS
        .iter()
        .map(|spec| format!("/{}", spec.name))
        .collect::<Vec<_>>()
        .join(", ");

    let text = format!(
        "How Krabb works, for answering questions about yourself. Krabb {VERSION} is a \
         self-hosted agent: a host process connects chat channels and clients to model and tool \
         plugins.\n\
         - Each conversation stores up to {} messages. Tool calls and results count as messages, \
         and the oldest are dropped beyond that.\n\
         - When the model's context fills up, older turns are replaced by a summary in what you \
         see, while the stored history stays intact. Users can also send /compact. Models with \
         no known context window see a /compact summary or the opening request, plus the \
         latest {} messages.\n\
         - Users personalize your name, personality, tone, and writing style with `krabb \
         hatch` or by sending /hatch with the change; your model rewrites KRAB.md and \
         KLAW.md from their words.\n\
         - Users steer conversations with slash commands: {commands}. /help lists the ones \
         available in the current chat.\n\
         When this is not enough and you have a web tool, read the documentation for this \
         version: the user guides start at {docs}/krabb-docs/README.md and the maintainer \
         handbook at {docs}/krabb-handbook/README.md, and the pages they link sit beside \
         them. Otherwise say you are unsure instead of guessing.",
        config.limits.messages,
        compaction::UNBUDGETED,
        docs = documentation_url(),
    );

    Message {
        id: format!("{}runtime", state::SYSTEM_CONTEXT),
        session: session.into(),
        role: Role::System,
        sender: None,
        content: vec![Content::Text { text }],
    }
}

/// Where the documentation of this exact version is served as plain Markdown, which a web tool
/// reads without a page around it and which never describes a newer release than this one. A
/// repository outside GitHub falls back to its own address.
pub(crate) fn documentation_url() -> String {
    let repository = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let repository = repository.strip_suffix(".git").unwrap_or(repository);

    match repository.strip_prefix("https://github.com/") {
        Some(path) => format!("https://raw.githubusercontent.com/{path}/v{VERSION}"),
        None => repository.to_owned(),
    }
}

pub(crate) fn context_at(session: &str, root: &Path) -> Vec<Message> {
    let instructions = [
        ("KRAB.md", "Krabb identity, values, and communication style."),
        ("KLAW.md", "Krabb behavioral instructions and workflows."),
    ];

    let header_bytes = instructions
        .iter()
        .map(|(name, description)| name.len() + description.len() + 32)
        .sum::<usize>();

    let file_limit = CONTEXT_LIMIT.saturating_sub(header_bytes) / instructions.len();
    let mut messages = Vec::with_capacity(instructions.len());

    for (name, description) in instructions {
        let Some(text) = context_file(&root.join(name), file_limit) else {
            continue;
        };

        messages.push(Message {
            id: format!("{}{name}", state::SYSTEM_CONTEXT),
            session: session.into(),
            role: Role::System,
            sender: None,
            content: vec![Content::Text { text: format!("{description}\n\n{text}") }],
        });
    }

    messages
}

fn context_file(path: &Path, limit: usize) -> Option<String> {
    if limit == 0 {
        return None;
    }

    let metadata = std::fs::symlink_metadata(path).ok()?;

    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return None;
    }

    let mut bytes = Vec::new();

    std::fs::File::open(path)
        .ok()?
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;

    if bytes.len() > limit {
        bytes.truncate(limit);
    }

    let mut value = String::from_utf8_lossy(&bytes).into_owned();

    while value.len() > limit {
        value.pop();
    }

    (!value.trim().is_empty()).then_some(value)
}
