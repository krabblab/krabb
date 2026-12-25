//! Names each CLI command for logs and decides which startup steps it goes through.

use super::*;

pub(crate) fn command_label(command: &Command) -> &'static str {
    match command {
        Command::Init(_) => "init",
        Command::Hatch(_) => "hatch",
        Command::Doctor(_) => "doctor",
        Command::Config(_) => "config",
        Command::Access { .. } => "access",
        Command::Approval { .. } => "approval",
        Command::Worktree { .. } => "worktree",
        Command::Client { .. } => "client",
        Command::Workspace { .. } => "workspace",
        Command::Status(_) => "status",
        Command::Version(_) => "version",
        Command::Completion { .. } => "completion",
        Command::Plugin { .. } => "plugin",
        Command::Ask(_) => "ask",
        Command::Schedule(_) => "schedule",
        Command::Memory(_) => "memory",
        Command::Tui(_) => "tui",
        Command::Data(_) => "data",
        Command::Service { .. } => "service",
        Command::Export(_) => "export",
        Command::Validate(_) => "validate",
        Command::Import(_) => "import",
        Command::Update(_) => "update",
        Command::Migrate(_) => "migrate",
        Command::Backup { .. } => "backup",
        Command::External(args) => match args.first().map(String::as_str) {
            Some("session") => "session",
            Some("delivery") => "delivery",
            Some("schedule") => "schedule",
            Some("data") => "data",
            _ => "external",
        },
    }
}

/// `update` settles an interrupted update itself, and version or completion output must not
/// wait on one.
pub(super) fn recovers(command: &Command) -> bool {
    !matches!(
        command,
        Command::Version(_) | Command::Completion { .. } | Command::Update(_) | Command::Migrate(_)
    ) && !trial(command)
}

/// Whether COMMAND goes on without a word about an import that was cut off: some settle or name it
/// themselves, and the others print only what a program reads.
pub(super) fn settles_imports(command: &Command) -> bool {
    matches!(
        command,
        Command::Import(_)
            | Command::Doctor(_)
            | Command::Status(_)
            | Command::Version(_)
            | Command::Completion { .. }
            | Command::Migrate(_)
    ) || trial(command)
}

/// Whether COMMAND is the start check an update runs as the service account in the middle of
/// its activation, which must find the home exactly as that activation left it.
pub(super) fn trial(command: &Command) -> bool {
    matches!(command, Command::Plugin { command: PluginCommand::Trial(_) })
}

/// Whether COMMAND first moves a home from before 0.1.0-rc.7.
///
/// Service commands are left alone, since the uninstaller runs `service uninstall` against the
/// folder it is about to purge, and so is a rollback, which goes back to the old layout. Reading
/// the version, completing shells, and moving by hand need no move either.
pub(super) fn moves(command: &Command) -> bool {
    !matches!(
        command,
        Command::Version(_)
            | Command::Completion { .. }
            | Command::Migrate(_)
            | Command::Service { .. }
    ) && !matches!(command, Command::Update(options) if options.rollback)
        && !trial(command)
}

/// Restoring a backup is what Krabb advises for a home it cannot open, so it checks the
/// schema of the backup instead of the home's.
pub(super) fn schema_gated(command: &Command) -> bool {
    !matches!(
        command,
        Command::Version(_)
            | Command::Completion { .. }
            | Command::Service { .. }
            | Command::Update(_)
            | Command::Init(InitArgs { force: true, .. })
            | Command::Backup { command: backup::Command::Restore(_) }
    ) && !trial(command)
}
