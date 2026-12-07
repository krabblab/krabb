use serde::Serialize;

/// Memory and CPU use of one process, as Linux reports it.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Usage {
    /// Resident memory now, in KiB.
    pub resident: u64,
    /// Highest resident memory since the process started, in KiB.
    pub peak: u64,
    /// User and system CPU time since the process started, in milliseconds.
    pub cpu: u64,
}

/// The host's own use, and its plugin processes' use added together.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Sample {
    pub host: Usage,
    pub plugins: Usage,
}

/// Samples PID and its direct children, or nothing where /proc is unavailable.
pub fn sample(pid: u32) -> Option<Sample> {
    let host = usage(pid)?;
    let mut plugins = Usage::default();

    for child in children(pid) {
        if let Some(usage) = usage(child) {
            plugins.resident += usage.resident;
            plugins.peak += usage.peak;
            plugins.cpu += usage.cpu;
        }
    }

    Some(Sample { host, plugins })
}

/// Memory the system can still hand out, in KiB, so a run under memory pressure shows it.
pub fn available() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;

    meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn usage(pid: u32) -> Option<Usage> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;

    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;

    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|value| value.parse::<u64>().ok())
    };

    // The command name may hold spaces, so fields are counted after its closing parenthesis.
    let fields = stat.rsplit_once(')')?.1.split_whitespace().collect::<Vec<_>>();
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;

    // /proc reports CPU time in USER_HZ, which Linux fixes at 100 for user space.
    Some(Usage { resident: field("VmRSS:")?, peak: field("VmHWM:")?, cpu: ticks * 10 })
}

fn children(pid: u32) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };

    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|candidate| parent(*candidate) == Some(pid))
        .collect()
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;

    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}
