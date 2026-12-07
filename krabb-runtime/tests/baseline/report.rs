use serde::Serialize;
use std::time::Duration;

use super::process::{Sample, Usage};

/// Milliseconds at the median, the 95th percentile and the maximum of a set of waits.
#[derive(Debug, Default, Serialize)]
pub struct Spread {
    pub count: usize,
    pub p50: u64,
    pub p95: u64,
    pub max: u64,
}

impl Spread {
    pub fn of(mut values: Vec<u64>) -> Self {
        values.sort_unstable();

        // Nearest rank, so every reported value is one that was measured.
        let rank = |share: f64| {
            let index = (share * values.len() as f64).ceil() as usize;
            values.get(index.saturating_sub(1)).copied().unwrap_or(0)
        };

        Self { count: values.len(), p50: rank(0.5), p95: rank(0.95), max: rank(1.0) }
    }
}

#[derive(Debug, Serialize)]
pub struct Idle {
    pub usage: Option<Sample>,
    /// CPU the host used per minute of idle time, in milliseconds.
    pub host_cpu_per_minute: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Storage {
    pub before: u64,
    pub after: u64,
}

#[derive(Debug, Serialize)]
pub struct Recovery {
    /// From starting the killed host again until it answers status.
    pub restart: u64,
    /// From starting the killed host again until every interrupted task runs again.
    pub resume: u64,
}

/// The local model's time per reply, which the host's waits include but do not cause.
#[derive(Debug, Serialize)]
pub struct Inference {
    /// The first reply, which loads the model.
    pub cold: u64,
    pub warm: Option<Spread>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub version: &'static str,
    pub target: String,
    pub workload: super::workload::Scale,
    pub startup: u64,
    pub idle: Idle,
    pub control: Spread,
    pub listing: Spread,
    pub foreground_wait: Spread,
    pub background_wait: Spread,
    /// Memory after each round of the load.
    pub rounds: Vec<Option<Sample>>,
    pub peak: Option<Sample>,
    pub storage: Storage,
    pub recovery: Recovery,
    pub inference: Option<Inference>,
    /// The least memory the system had available after any round, in KiB; sampled between
    /// rounds, so a brief low while the model works can fall between samples.
    pub available: Option<u64>,
}

pub fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

impl Report {
    pub fn summary(&self) -> String {
        let spread = |name: &str, spread: &Spread| {
            format!(
                "{name:<20} p50 {:>6} ms   p95 {:>6} ms   max {:>6} ms   ({} samples)\n",
                spread.p50, spread.p95, spread.max, spread.count
            )
        };

        let memory = |label: &str, sample: Option<Sample>, pick: fn(&Usage) -> u64| match sample {
            Some(sample) => format!(
                "{label:<20} host {} KiB   plugins {} KiB\n",
                pick(&sample.host),
                pick(&sample.plugins)
            ),
            None => format!("{label:<20} unavailable on this platform\n"),
        };

        let mut text = format!("Krabb baseline {} on {}\n\n", self.version, self.target);

        text.push_str(&format!("{:<20} {} ms\n", "Startup", self.startup));
        text.push_str(&memory("Idle memory", self.idle.usage, |usage| usage.resident));

        if let Some(cpu) = self.idle.host_cpu_per_minute {
            text.push_str(&format!("{:<20} {cpu} ms per minute\n", "Idle host CPU"));
        }

        text.push_str(&spread("Control acknowledged", &self.control));
        text.push_str(&spread("Task list", &self.listing));
        text.push_str(&spread("Foreground wait", &self.foreground_wait));
        text.push_str(&spread("Background wait", &self.background_wait));

        let rounds = self
            .rounds
            .iter()
            .map(|sample| sample.map_or("?".to_owned(), |sample| sample.host.resident.to_string()))
            .collect::<Vec<_>>()
            .join(", ");

        text.push_str(&format!("{:<20} host {rounds} KiB\n", "Memory per round"));
        text.push_str(&memory("Peak memory", self.peak, |usage| usage.peak));

        text.push_str(&format!(
            "{:<20} {} KiB after the load ({} KiB before)\n",
            "Storage",
            self.storage.after / 1024,
            self.storage.before / 1024
        ));

        text.push_str(&format!(
            "{:<20} restart {} ms   tasks resumed {} ms\n",
            "Recovery", self.recovery.restart, self.recovery.resume
        ));

        if let Some(inference) = &self.inference {
            text.push_str(&format!("{:<20} {} ms\n", "Cold inference", inference.cold));

            if let Some(warm) = &inference.warm {
                text.push_str(&spread("Warm inference", warm));
            }
        }

        if let Some(available) = self.available {
            text.push_str(&format!(
                "{:<20} {} MiB at the lowest\n",
                "System available",
                available / 1024
            ));
        }

        text
    }
}
