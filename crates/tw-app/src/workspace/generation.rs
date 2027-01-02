//! The shared debounce guard behind every scheduled follow-up that must
//! cancel itself when a newer event supersedes it (settings saves, symbol
//! inserts, command notices, preview follow in both directions).
//!
//! The pattern was previously five hand-rolled `u64` counters with the
//! same bump-capture-compare choreography scattered across the workspace
//! modules; this type gathers the invariant in one place: bumping
//! invalidates every value captured before it, and a scheduled task whose
//! captured generation is no longer current does nothing.

/// A monotonic generation counter for invalidating scheduled async work.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Generation {
    current: u64,
}

impl Generation {
    /// Invalidates all previously captured values and returns the new one.
    ///
    /// The counter wraps deliberately after 2^64 bumps. Wrap-around can make
    /// an astronomically old capture compare equal again, which is accepted:
    /// no scheduled task outlives that many bumps of the same counter.
    pub(crate) fn bump(&mut self) -> u64 {
        self.current = self.current.wrapping_add(1);
        self.current
    }

    /// Whether `captured` is still the newest generation: scheduled work
    /// whose captured generation no longer matches was superseded and must
    /// do nothing.
    pub(crate) fn is_current(&self, captured: u64) -> bool {
        captured == self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bump_invalidates_previous_captures() {
        let mut generation = Generation::default();
        let captured = generation.bump();
        assert!(generation.is_current(captured));
        let newer = generation.bump();
        assert!(!generation.is_current(captured));
        assert!(generation.is_current(newer));
    }
}
