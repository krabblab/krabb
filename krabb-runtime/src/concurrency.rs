//! How much work runs at once: the `[concurrency]` settings. A preset picks sensible values,
//! and any value set beside it overrides the preset.

use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// Values an operator may set; larger values would only queue work inside providers.
const ALLOWED: RangeInclusive<usize> = 1..=64;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Preset {
    /// One thing at a time, for small boards and local models.
    Minimal,
    /// Follows the machine's CPU cores.
    #[default]
    Standard,
    /// More headroom for large machines and remote providers.
    Parallel,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    #[serde(skip_serializing_if = "is_standard")]
    pub preset: Preset,
    /// Steps that run at once for each class: foreground requests and background tasks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workers: Option<usize>,
    /// Scheduled runs that run at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedules: Option<usize>,
    /// Model calls that run at once on each provider, within what its plugin accepts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<usize>,
}

fn is_standard(preset: &Preset) -> bool {
    *preset == Preset::Standard
}

impl Config {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        let invalid = [self.workers, self.schedules, self.calls]
            .into_iter()
            .flatten()
            .any(|value| !ALLOWED.contains(&value));

        if invalid {
            return Err(format!(
                "Concurrency limits must be between {} and {}.",
                ALLOWED.start(),
                ALLOWED.end()
            ));
        }

        Ok(())
    }

    pub fn workers(&self) -> usize {
        self.workers.unwrap_or_else(|| self.preset.workers(cores()))
    }

    pub fn schedules(&self) -> usize {
        self.schedules.unwrap_or_else(|| self.preset.workers(cores()))
    }

    pub fn calls(&self) -> usize {
        self.calls.unwrap_or_else(|| self.preset.calls())
    }
}

impl Preset {
    /// Workers on a machine with CORES cores.
    fn workers(self, cores: usize) -> usize {
        match self {
            Self::Minimal => 1,

            // At least 2, so one slow step never stalls a class, and at most 8, so a large
            // machine does not flood remote providers.
            Self::Standard => cores.clamp(2, 8),

            Self::Parallel => cores.saturating_mul(2).clamp(4, 32),
        }
    }

    /// Model calls per provider; each plugin also caps what it accepts.
    fn calls(self) -> usize {
        match self {
            Self::Minimal => 1,
            Self::Standard => 4,
            Self::Parallel => 16,
        }
    }
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_size_work_to_the_machine() {
        assert_eq!(Preset::Minimal.workers(16), 1);
        assert_eq!(Preset::Standard.workers(1), 2);
        assert_eq!(Preset::Standard.workers(4), 4);
        assert_eq!(Preset::Standard.workers(64), 8);
        assert_eq!(Preset::Parallel.workers(1), 4);
        assert_eq!(Preset::Parallel.workers(64), 32);

        assert_eq!(Preset::Minimal.calls(), 1);
        assert!(Preset::Parallel.calls() > Preset::Standard.calls());
    }

    #[test]
    fn settings_override_the_preset_and_reject_out_of_range_values() {
        let config = Config {
            preset: Preset::Minimal,
            workers: Some(16),
            schedules: Some(3),
            calls: Some(2),
        };

        assert_eq!(config.workers(), 16);
        assert_eq!(config.schedules(), 3);
        assert_eq!(config.calls(), 2);
        assert!(config.validate().is_ok());

        for value in [0, 65] {
            let config = Config { calls: Some(value), ..Config::default() };

            assert!(config.validate().is_err());
        }
    }

    #[test]
    fn presets_read_from_toml_and_defaults_stay_out_of_the_saved_file() {
        let config: Config = toml::from_str("preset = 'minimal'").unwrap();

        assert_eq!(config.calls(), 1);
        assert!(toml::to_string(&Config::default()).unwrap().trim().is_empty());
        assert!(Config::default().is_default());
    }
}
