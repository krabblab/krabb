//! Command-line arguments for `krabb`.

use crate::*;

#[derive(Debug, Parser)]
#[command(
    name = NAME,
    version = VERSION,
    about = "A self-hostable agent OS for native and external AI agents.",
    before_help = BANNER,
    styles = cli_styles(),
    disable_help_flag = true,
    disable_version_flag = true
)]
pub(crate) struct Cli {
    // Options every command shares come after each command's own, in the same order everywhere.
    #[arg(long, global = true, display_order = 900, help = "Print the result as JSON.")]
    pub(crate) json: bool,
    #[arg(long, global = true, display_order = 901, help = "Show error details.")]
    pub(crate) debug: bool,
    #[arg(long, global = true, display_order = 902, help = "Show progress and timing.")]
    pub(crate) verbose: bool,
    #[arg(
        short = 'v',
        visible_short_alias = 'V',
        long = "version",
        display_order = 903,
        action = ArgAction::Version,
        help = "Print version."
    )]
    pub(crate) version_flag: Option<bool>,
    #[arg(
        short = 'h',
        visible_short_alias = 'H',
        long = "help",
        global = true,
        display_order = 904,
        action = ArgAction::Help,
        required = false,
        help = "Print help."
    )]
    pub(crate) help: Option<bool>,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    #[command(about = "Set up Krabb step by step, or run single steps.")]
    Init(InitArgs),
    #[command(about = "Give your Krabb a name, a personality, and a way of writing.")]
    Hatch(HatchArgs),
    #[command(about = "Check configuration, plugins, credentials, and local state.")]
    Doctor(DoctorArgs),
    #[command(about = "Read or update Krabb configuration.")]
    Config(ConfigArgs),
    #[command(about = "Show or change what each role may do, globally or in one place.")]
    Access {
        #[command(subcommand)]
        command: crate::access::command::Command,
    },
    #[command(about = "List or forget the actions Krabb may always run without asking.")]
    Approval {
        #[command(subcommand)]
        command: crate::access::rules::Command,
    },
    #[command(about = "Give a remote client, such as an A2A caller, a new bearer token.")]
    Client {
        #[command(subcommand)]
        command: crate::remote::command::Command,
    },
    #[command(about = "Set up optional Git worktrees for channel conversations.")]
    Worktree {
        #[command(subcommand)]
        command: worktree::Command,
    },
    #[command(about = "Assign an existing workspace file to global or a channel/client.")]
    Workspace {
        #[arg(help = "Workspace file to assign.")]
        path: PathBuf,
        #[arg(long, help = "`global`, or a channel or client ID such as telegram or tui.")]
        owner: String,
    },
    #[command(about = "Show installation and daemon health.")]
    Status(Output),
    #[command(about = "Print the Krabb version.")]
    Version(Output),
    #[command(about = "Generate shell completion scripts.")]
    Completion {
        #[arg(value_enum, help = "Shell to generate completions for.")]
        shell: CompletionShell,
    },

    #[command(about = "Manage installed plugins.")]
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },

    #[command(about = "Send one prompt through an intelligence provider.")]
    Ask(Ask),

    #[command(hide = true, about = "Schedule and manage autonomous agent tasks.")]
    Schedule(ScheduleArgs),

    #[command(hide = true, about = "Search and manage scoped agent memories.")]
    Memory(NativePluginCommandArgs),

    #[command(hide = true, about = "Open the Krabb terminal interface.")]
    Tui(NativePluginCommandArgs),

    #[command(hide = true, about = "Explore and manage structured SQLite data.")]
    Data(NativePluginCommandArgs),

    #[command(
        about = "Install, uninstall, and control the native service.",
        arg_required_else_help = true,
        subcommand_required = true
    )]
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },

    #[command(about = "Update Krabb and the plugins it needs, or roll back the last update.")]
    Update(upgrade::Options),

    #[command(about = "Move a home kept in one folder into the folders your OS expects.")]
    Migrate(migrate::Args),

    #[command(
        about = "Back up, verify, restore, list, and remove copies of the configuration and data."
    )]
    Backup {
        #[command(subcommand)]
        command: backup::Command,
    },

    #[command(about = "Export the local configuration and plugin lock.")]
    Export(KrabbfileExport),
    #[command(about = "Validate a Krabbfile without changing local state.")]
    Validate(KrabbfileValidate),
    #[command(about = "Import a configuration and plugin lock.")]
    Import(KrabbfileImport),
    #[command(external_subcommand, hide = true)]
    External(Vec<String>),
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum CompletionShell {
    Bash,
    Fish,
    #[value(name = "powershell")]
    PowerShell,
    Zsh,
}

#[derive(Debug, Args)]
pub(crate) struct KrabbfileExport {
    #[arg(value_name = "PATH", help = "File or folder to write the Krabbfile to.")]
    pub(crate) destination: Option<PathBuf>,
    #[arg(long, value_name = "PATH", help = "Same as PATH, as an option.")]
    pub(crate) path: Option<PathBuf>,
    #[arg(long, help = "Overwrite an existing Krabbfile.")]
    pub(crate) force: bool,
}

#[derive(Debug, Args)]
pub(crate) struct KrabbfileValidate {
    #[arg(long, value_name = "PATH", help = "Read the Krabbfile from PATH.")]
    pub(crate) path: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct KrabbfileImport {
    #[arg(long, value_name = "PATH", help = "Read the Krabbfile from PATH.")]
    pub(crate) path: Option<PathBuf>,
    #[arg(short, long, help = "Skip the confirmation prompt.")]
    pub(crate) yes: bool,
    #[arg(long, help = "Allow changing an existing configuration and replacing plugins.")]
    pub(crate) force: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum PluginCommand {
    #[command(about = "Securely configure an installed plugin's secrets and settings.")]
    Setup(setup::Options),
    #[command(about = "Test an installed plugin's connection, or its conformance with --for.")]
    Check(PluginCheck),
    #[command(about = "Select the primary plugin for a capability, or add one with --also.")]
    Use(PluginUse),
    #[command(about = "List installed plugins.")]
    List(ListOutput),
    #[command(visible_alias = "add", about = "Install and activate one or more plugins.")]
    Install(PluginInstall),
    #[command(about = "Review available plugin updates, or apply them with -y.")]
    Update(PluginUpdate),
    #[command(about = "List the published versions of an official plugin.")]
    Versions(Id),
    #[command(
        visible_alias = "stop",
        about = "Detach a plugin from the runtime without uninstalling it."
    )]
    Detach(Id),
    #[command(visible_alias = "start", about = "Attach an installed plugin to the running daemon.")]
    Attach(Id),
    #[command(
        name = "uninstall",
        visible_alias = "remove",
        about = "Uninstall one or more plugins."
    )]
    Remove(PluginUninstall),
    /// Runs a start check on the image an administrator's update sends on stdin; an internal
    /// step between that update and the service account, of the same release.
    #[command(hide = true)]
    Trial(PluginTrial),
}

#[derive(Debug, Args)]
pub(crate) struct PluginTrial {
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    #[arg(long, value_name = "DIRECTORY")]
    pub(crate) home: PathBuf,
}

#[derive(Debug, Args)]
pub(crate) struct PluginCheck {
    #[arg(value_name = "ID", help = "Plugin ID, such as codex or telegram.")]
    pub(crate) id: String,
    #[arg(
        long = "for",
        value_name = "CAPABILITY",
        help = "Run the conformance suite for a capability."
    )]
    pub(crate) capability: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct PluginUse {
    #[arg(value_name = "ID", help = "Plugin ID, such as codex or telegram.")]
    pub(crate) id: String,
    #[arg(long = "for", value_name = "CAPABILITY", help = "Capability the plugin serves.")]
    pub(crate) capability: String,
    #[arg(long, help = "Add the plugin next to the primary instead of replacing it.")]
    pub(crate) also: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SessionId {
    #[arg(value_name = "ID", help = "Session ID, as `krabb session list` shows it.")]
    pub(crate) id: String,
}

#[derive(Debug, Args)]
pub(crate) struct SessionShow {
    #[arg(value_name = "ID", help = "Session ID, as `krabb session list` shows it.")]
    pub(crate) id: String,
    #[arg(
        long,
        value_name = "MESSAGE",
        help = "Show only this message and the few around it, as `krabb session search` finds it."
    )]
    pub(crate) message: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct SessionSearch {
    #[arg(required = true, value_name = "WORDS", help = "Words the message must contain.")]
    pub(crate) words: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum SessionCommand {
    #[command(about = "Create a durable session.")]
    New(SessionNew),
    #[command(about = "List durable sessions.")]
    List(ListOutput),
    #[command(about = "Find past messages by the words in them.")]
    Search(SessionSearch),
    #[command(about = "Show a session transcript and metadata.")]
    Show(SessionShow),
    #[command(about = "Fork a session into a new session.")]
    Fork(Fork),
    #[command(about = "Change the model used by a session.")]
    Model(SessionModel),
    #[command(about = "Cancel an active session turn.")]
    Cancel(SessionId),
    #[command(about = "Delete a session and reclaim its worktree.")]
    Delete(SessionDelete),
}

#[derive(Debug, Subcommand)]
pub(crate) enum DeliveryCommand {
    #[command(about = "List pending and uncertain deliveries.")]
    List(ListOutput),
    #[command(about = "Retry a delivery explicitly.")]
    Retry(Name),
    #[command(about = "Drop one delivery or all matching deliveries without retrying them.")]
    Drop(delivery::Drop),
}

#[derive(Debug, Parser)]
#[command(
    name = "session",
    about = "Manage durable agent sessions.",
    styles = cli_styles(),
    disable_help_flag = true
)]
pub(crate) struct SessionCli {
    #[arg(long, global = true, help = "Print the result as JSON.")]
    pub(crate) json: bool,
    #[arg(long, global = true, hide = true)]
    pub(crate) debug: bool,
    #[arg(long, global = true, hide = true)]
    pub(crate) verbose: bool,
    #[arg(
        short = 'h',
        visible_short_alias = 'H',
        long = "help",
        global = true,
        action = ArgAction::Help,
        required = false,
        help = "Print help."
    )]
    pub(crate) help: Option<bool>,
    #[command(subcommand)]
    pub(crate) command: SessionCommand,
}

#[derive(Debug, Parser)]
#[command(
    name = "delivery",
    about = "Manage pending channel deliveries.",
    styles = cli_styles(),
    disable_help_flag = true
)]
pub(crate) struct DeliveryCli {
    #[arg(long, global = true, help = "Print the result as JSON.")]
    pub(crate) json: bool,
    #[arg(long, global = true, hide = true)]
    pub(crate) debug: bool,
    #[arg(long, global = true, hide = true)]
    pub(crate) verbose: bool,
    #[arg(
        short = 'h',
        visible_short_alias = 'H',
        long = "help",
        global = true,
        action = ArgAction::Help,
        required = false,
        help = "Print help."
    )]
    pub(crate) help: Option<bool>,
    #[command(subcommand)]
    pub(crate) command: DeliveryCommand,
}

#[derive(Debug, Args)]
#[command(disable_help_subcommand = true)]
pub(crate) struct ScheduleArgs {
    #[command(subcommand)]
    pub(crate) command: Option<ScheduleCommand>,
}

#[derive(Debug, Args)]
pub(crate) struct NativePluginCommandArgs {
    #[arg(
        allow_hyphen_values = true,
        trailing_var_arg = true,
        help = "The plugin's command and its arguments. Run it with `help` to list them."
    )]
    pub(crate) args: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ScheduleCommand {
    #[command(about = "Show schedule help.")]
    Help,
    #[command(about = "Propose a one-time or recurring task.")]
    Add(ScheduleValues),
    #[command(about = "List scheduled tasks.")]
    List(ScheduleValues),
    #[command(about = "Approve and activate a task.")]
    Approve(ScheduleValues),
    #[command(about = "Run an active task now.")]
    Run(ScheduleValues),
    #[command(about = "Retry a task paused after failure or skipped while offline.")]
    Retry(ScheduleValues),
    #[command(about = "Pause an active task.")]
    Pause(ScheduleValues),
    #[command(about = "Resume a paused task.")]
    Resume(ScheduleValues),
    #[command(about = "Cancel a task.")]
    Cancel(ScheduleValues),
    #[command(about = "Show task execution history.")]
    History(ScheduleValues),
    #[command(hide = true)]
    Remove(ScheduleValues),
}

#[derive(Debug, Args)]
pub(crate) struct ScheduleValues {
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        help = "The task and its options. Run `krabb schedule help` to list them."
    )]
    pub(crate) values: Vec<String>,
}

impl ScheduleCommand {
    pub(crate) fn into_values(self) -> Vec<String> {
        let (action, values) = match self {
            Self::Help => ("help", Vec::new()),
            Self::Add(args) => ("add", args.values),
            Self::List(args) => ("list", args.values),
            Self::Approve(args) => ("approve", args.values),
            Self::Run(args) => ("run", args.values),
            Self::Retry(args) => ("retry", args.values),
            Self::Pause(args) => ("pause", args.values),
            Self::Resume(args) => ("resume", args.values),
            Self::Cancel(args) => ("cancel", args.values),
            Self::History(args) => ("history", args.values),
            Self::Remove(args) => ("remove", args.values),
        };

        std::iter::once(action.to_owned()).chain(values).collect()
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum ServiceCommand {
    #[command(about = "Install the native service definition.")]
    Install(ServiceInstall),
    #[command(name = "uninstall", about = "Uninstall the native service.")]
    Remove(ServiceRemove),
    #[command(about = "Show native service status.")]
    Status,
    #[command(about = "Start the native service.")]
    Start,
    #[command(about = "Stop the native service.")]
    Stop,
    #[command(about = "Restart the native service.")]
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Args)]
#[command(arg_required_else_help = true, subcommand_required = true)]
pub(crate) struct ConfigArgs {
    #[command(subcommand)]
    pub(crate) command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    #[command(about = "Show all settings or one setting.")]
    Get(ConfigGet),
    #[command(about = "Set one setting using KEY=VALUE.")]
    Set(ConfigSet),
}

#[derive(Debug, Args)]
pub(crate) struct ConfigGet {
    #[arg(value_name = "KEY", help = "Dotted setting name, such as clients.tui.tools.")]
    pub(crate) key: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ConfigSet {
    #[arg(value_name = "KEY=VALUE", help = "Dotted key and TOML value to set.")]
    pub(crate) assignment: String,
    #[arg(long, help = "Restart the running daemon to apply restart-required settings.")]
    pub(crate) force: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ServiceInstall {
    #[arg(long, help = "Replace an existing service definition.")]
    pub(crate) force: bool,
    #[arg(long, help = "Install a system service run by its own account, as an administrator.")]
    pub(crate) system: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ServiceRemove {
    #[arg(short, long, help = "Skip the confirmation prompt.")]
    pub(crate) yes: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SessionNew {
    #[arg(help = "Session identifier.")]
    pub(crate) id: String,
    #[arg(long, help = "Model identifier.")]
    pub(crate) model: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct Fork {
    #[arg(help = "Source session identifier.")]
    pub(crate) source: String,
    #[arg(help = "Target session identifier.")]
    pub(crate) target: String,
}

#[derive(Debug, Args)]
pub(crate) struct SessionModel {
    #[arg(help = "Session identifier.")]
    pub(crate) id: String,
    #[arg(help = "Model name, or inherit to follow a channel's configured model.")]
    pub(crate) model: String,
}

#[derive(Debug, Args)]
pub(crate) struct SessionDelete {
    #[arg(help = "Session identifier.")]
    pub(crate) id: String,
    #[arg(short, long, help = "Skip the confirmation prompt.")]
    pub(crate) yes: bool,
}

#[derive(Debug, Args)]
pub(crate) struct Output {
    #[arg(long, display_order = 900, help = "Print the result as JSON.")]
    pub(crate) json: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ListOutput {
    #[arg(value_name = "PAGE", default_value_t = 1, help = "Page number to display.")]
    pub(crate) page: usize,
    #[arg(long, display_order = 900, help = "Print every page as JSON.")]
    pub(crate) json: bool,
}

#[derive(Debug, Args)]
pub(crate) struct PluginUpdate {
    #[arg(short, long, help = "Apply the updates listed by the preview.")]
    pub(crate) yes: bool,
    #[arg(long, display_order = 900, help = "Print the preview or result as JSON.")]
    pub(crate) json: bool,
}

#[derive(Debug, Args)]
pub(crate) struct InitArgs {
    #[arg(
        value_enum,
        value_name = "STEP",
        help = "Steps to run, always in the order shown. Without any, all of them."
    )]
    pub(crate) steps: Vec<crate::onboard::Step>,
    #[arg(long, value_name = "ID", help = "Intelligence provider to install and select.")]
    pub(crate) provider: Option<String>,
    #[arg(
        long,
        value_name = "PRESET",
        help = "Security preset to save: restricted, hardened, standard, loose, or unrestricted."
    )]
    pub(crate) preset: Option<String>,
    #[arg(long, value_name = "ID", help = "Channel or client to talk through, or none.")]
    pub(crate) channel: Option<String>,
    #[arg(
        long,
        conflicts_with_all = ["steps", "provider", "preset", "channel"],
        help = "Reset all Krabb home data and recreate its defaults."
    )]
    pub(crate) force: bool,
    #[arg(short, long, help = "Skip the confirmation prompt.")]
    pub(crate) yes: bool,
}

/// Wishes come as free text or flags; with neither, a terminal asks for them.
#[derive(Debug, Default, Args)]
pub(crate) struct HatchArgs {
    #[arg(help = "The change you want, in your own words.")]
    pub(crate) wishes: Vec<String>,
    #[arg(long, help = "Name your Krabb uses for itself.")]
    pub(crate) name: Option<String>,
    #[arg(long, help = "What your Krabb should call you.")]
    pub(crate) call: Option<String>,
    #[arg(long, help = "Its personality, in your own words.")]
    pub(crate) personality: Option<String>,
    #[arg(long, help = "Its tone of voice.")]
    pub(crate) voice: Option<String>,
    #[arg(long, help = "How it writes replies.")]
    pub(crate) writing: Option<String>,
    #[arg(long, help = "How it gets things done.")]
    pub(crate) work: Option<String>,
    #[arg(long, help = "Which language it uses.")]
    pub(crate) language: Option<String>,
    #[arg(long, help = "Anything else it should know about itself or you.")]
    pub(crate) notes: Option<String>,
    #[arg(
        long,
        conflicts_with_all = [
            "wishes", "name", "call", "personality", "voice", "writing", "work", "language", "notes"
        ],
        help = "Restore the previous personality."
    )]
    pub(crate) undo: bool,
    #[arg(short, long, help = "Save without the preview and confirmation.")]
    pub(crate) yes: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DoctorArgs {
    #[arg(long, help = "Create missing safe local state without overwriting configuration.")]
    pub(crate) fix: bool,
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with = "fix",
        help = "Write a redacted diagnostic bundle to FILE for troubleshooting."
    )]
    pub(crate) bundle: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct Source {
    pub(crate) id: String,
    pub(crate) source: Option<String>,
    pub(crate) revision: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) yes: bool,
}

#[derive(Debug, Args)]
pub(crate) struct PluginInstall {
    #[arg(
        value_name = "ID[@VERSION]",
        required = true,
        num_args = 1..,
        help = "Official plugin IDs, optionally pinned to a published version or @latest."
    )]
    pub(crate) ids: Vec<String>,
    #[arg(
        long,
        value_name = "SOURCE",
        help = "Use a local path, Git URL, or verified archive (one plugin only)."
    )]
    pub(crate) source: Option<String>,
    #[arg(long, value_name = "REVISION", help = "Pin the selected Git source revision.")]
    pub(crate) revision: Option<String>,
    #[arg(long, help = "Link a local build instead of copying its executable.")]
    pub(crate) link: bool,
    #[arg(long, help = "Install and pin the newest version, pre-releases included.")]
    pub(crate) unstable: bool,
    #[arg(short, long, help = "Skip replacement confirmation.")]
    pub(crate) yes: bool,
    /// Prints nothing on success, for guides that report the result in their own words.
    #[arg(skip)]
    pub(crate) quiet: bool,
}

pub(crate) struct SourceRoot {
    pub(crate) path: PathBuf,
    pub(crate) temp: Option<PathBuf>,
}
