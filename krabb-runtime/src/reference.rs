//! The command reference page, rendered from the CLI itself so the docs always match it.

use super::*;

const PAGE: &str = "krabb-docs/reference.md";

const LEAD: &str = "Every built-in `krabb` command, its arguments, and its options, generated \
from the CLI's own help. Installed plugins can add commands of their own, which `krabb help` \
lists. [Commands](commands.md) explains how each command behaves.";

/// The docs wrap prose at this many columns.
const WIDTH: usize = 100;

/// Renders the reference page from the same command tree shell completion uses.
pub(crate) fn reference() -> String {
    let mut command = completion::completion_command().bin_name(NAME);

    command.build();

    let groups: Vec<&clap::Command> = visible(&command).collect();
    let mut page = String::from("# Command Reference\n\n");

    page.push_str(&wrap(LEAD));
    page.push_str("\n\n## Table Of Contents\n\n- [Global Options](#global-options)\n");

    for group in &groups {
        let title = title(&[group.get_name()]);

        page.push_str(&format!("- [{title}](#{})\n", anchor(&title)));
    }

    page.push_str("\n## Global Options\n\nEvery command accepts these options.\n\n");
    page.push_str(&table(command.get_arguments().filter(|arg| arg.is_global_set())));

    for group in groups {
        section(&mut page, group, &[group.get_name()], 2);
    }

    page
}

fn section(page: &mut String, command: &clap::Command, path: &[&str], depth: usize) {
    let title = title(path);

    page.push_str(&format!("\n{} {title}\n\n", "#".repeat(depth)));

    if let Some(about) = command.get_long_about().or(command.get_about()) {
        page.push_str(&format!("{}\n\n", wrap(&about.to_string())));
    }

    let usage = command.clone().render_usage().to_string();
    let usage = usage.trim().trim_start_matches("Usage:").trim();

    page.push_str(&format!("```text\n{usage}\n```\n"));

    let own: Vec<&clap::Arg> = command.get_arguments().filter(|arg| shown(arg)).collect();

    if !own.is_empty() {
        page.push('\n');
        page.push_str(&table(own.into_iter()));
    }

    for subcommand in visible(command) {
        let mut path = path.to_vec();

        path.push(subcommand.get_name());
        section(page, subcommand, &path, (depth + 1).min(4));
    }
}

/// Subcommands a person may run, without clap's own `help` command.
fn visible(command: &clap::Command) -> impl Iterator<Item = &clap::Command> {
    command
        .get_subcommands()
        .filter(|command| !command.is_hide_set() && command.get_name() != "help")
}

/// A command's own arguments: global options are listed once, at the top.
fn shown(arg: &clap::Arg) -> bool {
    !arg.is_hide_set()
        && !arg.is_global_set()
        && !matches!(arg.get_id().as_str(), "help" | "version")
}

fn table<'a>(args: impl Iterator<Item = &'a clap::Arg>) -> String {
    let mut table = String::from("| Argument | Description |\n| --- | --- |\n");

    for arg in args {
        let help = arg.get_long_help().or(arg.get_help()).map(|help| plain(&help.to_string()));
        let mut description = help.unwrap_or_default();

        let values: Vec<String> = arg
            .get_possible_values()
            .iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| format!("`{}`", value.get_name()))
            .collect();

        if !values.is_empty() {
            description.push_str(&format!(" One of {}.", values.join(", ")));
        }

        table.push_str(&format!("| `{}` | {} |\n", name(arg), description.trim()));
    }

    table
}

/// How the argument is written on the command line, as help shows it.
fn name(arg: &clap::Arg) -> String {
    let value = arg
        .get_value_names()
        .map(|names| names.iter().map(|name| format!("<{name}>")).collect::<Vec<_>>().join(" "));

    if arg.is_positional() {
        return value.unwrap_or_else(|| format!("<{}>", arg.get_id()));
    }

    let mut flags = Vec::new();

    if let Some(short) = arg.get_short() {
        flags.push(format!("-{short}"));
    }

    if let Some(long) = arg.get_long() {
        flags.push(format!("--{long}"));
    }

    let flags = flags.join(", ");
    let takes = arg.get_num_args().is_some_and(|range| range.takes_values());

    match value {
        Some(value) if takes => format!("{flags} {value}"),
        _ => flags,
    }
}

/// The heading for a command path, such as `krabb backup create`.
fn title(path: &[&str]) -> String {
    format!("{NAME} {}", path.join(" "))
}

/// The anchor GitHub and the site give a heading.
fn anchor(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter_map(|letter| match letter {
            'a'..='z' | '0'..='9' | '-' | '_' => Some(letter),
            ' ' => Some('-'),
            _ => None,
        })
        .collect()
}

/// Prose wrapped at the docs' width, without breaking a word.
fn wrap(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();

    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.len() + 1 + word.len() <= WIDTH => {
                line.push(' ');
                line.push_str(word);
            }

            _ => lines.push(word.to_owned()),
        }
    }

    lines.join("\n")
}

/// Help text on one line, safe inside a Markdown table cell.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `make reference` sets this to rewrite the page instead of checking it.
    const WRITE: &str = "KRABB_REFERENCE";

    #[test]
    fn the_command_reference_matches_the_cli() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(PAGE);
        let page = reference();

        if std::env::var_os(WRITE).is_some() {
            std::fs::write(&path, &page).unwrap();
            return;
        }

        let saved = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");

        assert!(saved == page, "{PAGE} is out of date: run `make reference`.");
    }

    #[test]
    fn every_command_and_its_options_appear() {
        let page = reference();

        assert!(page.contains("\n## krabb backup\n"));
        assert!(page.contains("\n### krabb backup create\n"));
        assert!(page.contains("| `--to <TO>` |") || page.contains("| `--to <"));
        assert!(page.contains("- [krabb backup](#krabb-backup)"));

        // Global options are listed once, at the top, not under every command.
        let init = page.split("\n## krabb init\n").nth(1).unwrap().split("\n## ").next().unwrap();

        assert!(page.contains("## Global Options\n\nEvery command accepts these options."));
        assert!(!init.contains("| `--json` |"));

        let prose =
            page.lines().filter(|line| !line.starts_with('|') && !line.starts_with("krabb"));

        assert!(
            prose.clone().all(|line| line.len() <= WIDTH),
            "{:?}",
            prose.max_by_key(|l| l.len())
        );
    }
}
