//! Shell completion scripts and CLI help that lists installed plugin commands.

use super::*;

pub(super) fn completion(shell: CompletionShell) -> std::io::Result<()> {
    let mut command = completion_command();

    let mut output = std::io::BufWriter::new(std::io::stdout().lock());
    let name = completion_name();

    generate_completion(shell, &mut command, name, &mut output);
    output.flush()
}

/// Every command a person can run, including session and delivery, which have parsers of
/// their own, so completion and the command reference cover the same tree.
pub(crate) fn completion_command() -> clap::Command {
    let mut command =
        Cli::command().subcommand(SessionCli::command()).subcommand(DeliveryCli::command());

    for name in ["schedule", "memory", "tui", "data"] {
        command = command.mut_subcommand(name, |subcommand| subcommand.hide(false));
    }

    command
}

pub(crate) fn generate_completion(
    shell: CompletionShell,
    command: &mut clap::Command,
    name: &str,
    output: &mut dyn Write,
) {
    match shell {
        CompletionShell::Bash => generate(shells::Bash, command, name, output),
        CompletionShell::Fish => generate(shells::Fish, command, name, output),
        CompletionShell::PowerShell => generate(shells::PowerShell, command, name, output),
        CompletionShell::Zsh => generate(shells::Zsh, command, name, output),
    }
}

fn completion_name() -> &'static str {
    completion_name_from(std::env::args_os().next().as_deref())
}

pub(crate) fn completion_name_from(argv0: Option<&std::ffi::OsStr>) -> &'static str {
    let Some(value) = argv0.and_then(|value| value.to_str()) else {
        return NAME;
    };

    let name = value.rsplit(['/', '\\']).next().unwrap_or(value);
    let name = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("exe") => stem,
        _ => name,
    };

    if name.eq_ignore_ascii_case("krabb") { "krabb" } else { NAME }
}

pub(super) fn print_help_with_plugins(root: &Path) -> Result<(), PluginError> {
    print!("{}", style_cli_help(&help_text_with_plugins(root)?));
    Ok(())
}

/// The CLI with the help banner only on a terminal, so logs and scripts get only the help text.
pub(super) fn cli_command() -> clap::Command {
    let command = Cli::command().version(version_label());

    if std::io::stdout().is_terminal() {
        command.before_help(banner(terminal::columns()))
    } else {
        command.before_help(None::<&str>)
    }
}

pub(crate) fn help_text_with_plugins(root: &Path) -> Result<String, PluginError> {
    let mut command = cli_command();
    let mut help = command.render_help().to_string();

    let commands = available_commands(root)?;

    let (conditional, plugins): (BTreeMap<_, _>, BTreeMap<_, _>) =
        commands.into_iter().partition(|(name, owners)| {
            native_command(name)
                && owners.iter().all(|(owner, _)| owner.starts_with(RUNTIME_COMMAND_OWNER))
        });

    let conditional_help = command_help_section("Conditional Commands", &conditional);
    let plugin_help = command_help_section("Plugin Commands", &plugins);

    if let Some(index) = help.find("\nOptions:") {
        help.insert_str(index, &format!("{conditional_help}{plugin_help}"));
    } else {
        help.push_str(&conditional_help);
        help.push_str(&plugin_help);
    }

    Ok(help)
}

fn command_help_section(
    title: &str,
    commands: &BTreeMap<String, Vec<(String, CommandSpec)>>,
) -> String {
    let mut help = format!("\n{title}:\n");

    if commands.is_empty() {
        help.push_str("  (none available)\n");
    } else {
        let width = commands.keys().map(String::len).max().unwrap_or_default();

        for (name, owners) in commands {
            let descriptions = owners
                .iter()
                .map(|(_, command)| command.description.as_str())
                .collect::<BTreeSet<_>>();

            let description = if descriptions.len() == 1 {
                descriptions.first().copied().unwrap_or_default()
            } else {
                "conflicting registrations"
            };

            help.push_str(&format!("  {name:<width$}  {description}\n"));
        }
    }

    help
}
