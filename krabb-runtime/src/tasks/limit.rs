//! The limits that end a step of a background task. The task goes on in its next step.

use super::*;

/// The limit that a step reached, with the value it had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Limit {
    Rounds(usize),
    Calls(usize),
    Tokens(u64),
}

impl std::fmt::Display for Limit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rounds(value) => write!(formatter, "{value} rounds with tools"),
            Self::Calls(value) => write!(formatter, "{value} tool calls"),
            Self::Tokens(value) => write!(formatter, "{value} tokens"),
        }
    }
}

impl Limit {
    /// The error of a reply, which has no next step to go on in.
    pub fn error(self) -> PluginError {
        Box::new(Exceeded(self))
    }

    /// Asks the model for the checkpoint that ends its step.
    pub fn request(self) -> String {
        format!(
            "This step ends now, because it is at its limit of {self}. Call {CHECKPOINT}, the only \
             tool left. Say in summary what is done, what you learned that the next step needs, \
             and the exact next action. Use state continue unless the whole goal is achieved, you \
             wait for something outside, or you need the user. The host then goes on with the task \
             in a new step, which starts from this checkpoint."
        )
    }
}

/// A reply ended at a limit. Nobody can raise it, so the message names the way out itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Exceeded(Limit);

impl std::fmt::Display for Exceeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "This reply reached its limit of {}. Ask for less at once, or add \
             `do it in the background`.",
            self.0
        )
    }
}

impl std::error::Error for Exceeded {}

/// A step ended at a limit without a usable checkpoint, and no action of the host is left open.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reached {
    pub limit: Limit,
    /// Whether the provider ran tools inside its own call, whose results are not saved.
    pub inside: bool,
}

impl std::fmt::Display for Reached {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "The step reached its limit of {}.", self.limit)
    }
}

impl std::error::Error for Reached {}

/// What a step has used of its budget so far.
#[derive(Debug, Default)]
pub(crate) struct Spent {
    pub tokens: u64,
    /// The input that the provider reported for the last call, and what the host had estimated.
    last: Option<(u64, u64)>,
}

impl Spent {
    pub fn add(&mut self, reported: Option<u64>, estimated: u64, output: u64) {
        self.tokens =
            self.tokens.saturating_add(reported.unwrap_or(estimated)).saturating_add(output);

        self.last = reported.filter(|_| estimated > 0).map(|reported| (reported, estimated));
    }

    /// Whether a call with an ESTIMATED input and at most REPLY tokens of output still leaves
    /// room in BUDGET for the checkpoint after it, which is a call of the same size.
    ///
    /// The host's estimate can be far from what the provider counts, so it is corrected by how
    /// far off it was the last time. No call is larger than the WINDOW of the model.
    pub fn fits(&self, estimated: u64, reply: u64, budget: u64, window: Option<u64>) -> bool {
        let input = self.last.map_or(estimated, |(reported, before)| {
            let corrected = u128::from(estimated) * u128::from(reported) / u128::from(before);

            u64::try_from(corrected).unwrap_or(u64::MAX).max(estimated)
        });

        let call = input.min(window.unwrap_or(u64::MAX)).saturating_add(reply);

        self.tokens.saturating_add(call.saturating_mul(2)) <= budget
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_goes_out_only_while_a_checkpoint_still_fits_after_it() {
        let mut spent = Spent::default();

        spent.add(Some(20_000), 20_000, 1_000);

        assert!(spent.fits(20_000, 4_000, 69_000, None));
        assert!(!spent.fits(20_000, 4_000, 68_999, None));
    }

    #[test]
    fn a_low_estimate_is_corrected_by_what_the_provider_counted() {
        let mut spent = Spent::default();

        spent.add(Some(30_000), 10_000, 0);

        // 11,000 estimated are 33,000 for this provider, or 25,000 when no more fit its window.

        assert!(spent.fits(11_000, 1_000, 98_000, None));
        assert!(!spent.fits(11_000, 1_000, 97_999, None));
        assert!(spent.fits(11_000, 1_000, 82_000, Some(25_000)));
    }

    #[test]
    fn a_high_estimate_is_never_lowered_and_missing_usage_is_estimated() {
        let mut spent = Spent::default();

        spent.add(Some(1), 10_000, 0);

        assert!(!spent.fits(10_000, 0, 20_000, None));

        let mut unreported = Spent::default();

        unreported.add(None, 10_000, 500);

        assert_eq!(unreported.tokens, 10_500);
    }

    #[test]
    fn every_limit_names_its_value() {
        assert_eq!(
            Limit::Tokens(128_000).error().to_string(),
            "This reply reached its limit of 128000 tokens. Ask for less at once, or add \
             `do it in the background`."
        );

        assert_eq!(
            Reached { limit: Limit::Rounds(8), inside: false }.to_string(),
            "The step reached its limit of 8 rounds with tools."
        );
    }
}
