//! How much background work runs at once: the `[concurrency]` settings, and defaults that
//! follow the machine's CPU cores.

use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// Values an operator may set; larger values would only queue work inside providers.
const ALLOWED: RangeInclusive<usize> = 1..=64;

/// Defaults stay at 2 or more so one slow step never stalls a class, and at 8 or fewer so a
/// large machine does not flood remote providers.
const SCALED: RangeInclusive<usize> = 2..=8;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    /// Steps that run at once for each class: foreground requests and background tasks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workers: Option<usize>,
    /// Scheduled runs that run at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedules: Option<usize>,
}

impl Config {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        let invalid = [self.workers, self.schedules]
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
        self.workers.unwrap_or_else(|| scaled(cores()))
    }

    pub fn schedules(&self) -> usize {
        self.schedules.unwrap_or_else(|| scaled(cores()))
    }
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// The default for a machine with CORES cores.
fn scaled(cores: usize) -> usize {
    cores.clamp(*SCALED.start(), *SCALED.end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_cores_within_bounds() {
        assert_eq!(scaled(1), 2);
        assert_eq!(scaled(4), 4);
        assert_eq!(scaled(64), 8);
    }

    #[test]
    fn settings_override_defaults_and_reject_out_of_range_values() {
        let config = Config { workers: Some(16), schedules: Some(1) };

        assert_eq!(config.workers(), 16);
        assert_eq!(config.schedules(), 1);
        assert!(config.validate().is_ok());

        for value in [0, 65] {
            assert!(Config { workers: Some(value), schedules: None }.validate().is_err());
            assert!(Config { workers: None, schedules: Some(value) }.validate().is_err());
        }
    }

    #[test]
    fn unset_settings_stay_out_of_the_saved_file() {
        let saved = toml::to_string(&Config::default()).unwrap();

        assert!(saved.trim().is_empty());
        assert!(Config::default().is_default());
    }
}
