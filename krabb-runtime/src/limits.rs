//! What one reply, or one step of a background task, may use.

/// What a turn may use of a model that reports a small window, or none.
const USUAL_TURN_TOKENS: u64 = 128_000;

/// The limits of a turn. They are no settings: only tests change them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Steps with tools in one reply.
    pub steps: usize,
    /// Input and output tokens of all steps of one turn together. Without it, the turn follows
    /// the window of its model.
    pub turn_tokens: Option<u64>,
    /// Tokens that the model may write in one step.
    pub reply_tokens: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { steps: 8, turn_tokens: None, reply_tokens: 4_096 }
    }
}

impl Limits {
    /// Tokens that one turn may use with a model of WINDOW tokens. Every call sends the turn
    /// again, so a request that fills the window still leaves room for another.
    pub fn budget(&self, window: Option<u64>) -> u64 {
        self.turn_tokens
            .unwrap_or_else(|| window.unwrap_or(0).saturating_mul(2).max(USUAL_TURN_TOKENS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_follows_the_window_of_its_model() {
        let usual = Limits::default();

        assert_eq!(usual.budget(None), 128_000);
        assert_eq!(usual.budget(Some(32_768)), 128_000);
        assert_eq!(usual.budget(Some(200_000)), 400_000);
        assert_eq!(usual.budget(Some(u64::MAX)), u64::MAX);
    }
}
