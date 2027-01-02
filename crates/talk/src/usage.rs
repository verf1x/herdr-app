//! Local record totals. A provider charge and a local estimate must never
//! be added for the same tokens. Rates belong only to the person's window.
use serde::{Deserialize, Serialize};

/// Disjoint buckets. Cached input does not also count as regular input.
/// Reasoning is included in output when the provider includes it there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parts {
    pub input: u64,
    pub output: u64,
    pub read: u64,
    pub write: u64,
}

impl Parts {
    pub fn total(self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.read)
            .saturating_add(self.write)
    }

    pub fn since(self, before: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(before.input)?,
            output: self.output.checked_sub(before.output)?,
            read: self.read.checked_sub(before.read)?,
            write: self.write.checked_sub(before.write)?,
        })
    }

    fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.read = self.read.saturating_add(other.read);
        self.write = self.write.saturating_add(other.write);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    /// Includes any tokens the agent did not classify.
    pub tokens: u64,
    /// Number of tokens covered by the provider's recorded USD charge.
    pub covered: u64,
    /// Billionths of a dollar. An explicit zero differs from no charge data.
    pub usd_nanos: Option<u64>,
    /// Only known categories without a provider charge.
    pub unpriced: Parts,
}

impl Day {
    pub fn record(&mut self, tokens: u64, parts: Parts, usd_nanos: Option<u64>) {
        self.tokens = self.tokens.saturating_add(tokens);
        if let Some(amount) = usd_nanos {
            self.covered = self.covered.saturating_add(tokens);
            self.usd_nanos = Some(self.usd_nanos.unwrap_or_default().saturating_add(amount));
        } else if parts.total() <= tokens {
            self.unpriced.add(parts);
        }
    }

    pub fn add(&mut self, other: Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.covered = self.covered.saturating_add(other.covered);
        if let Some(amount) = other.usd_nanos {
            self.usd_nanos = Some(self.usd_nanos.unwrap_or_default().saturating_add(amount));
        }
        self.unpriced.add(other.unpriced);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    pub agent: String,
    /// Empty when no model could be attributed without guessing.
    pub model: String,
    /// Same local midnights and order as the agent totals.
    pub days: Vec<Day>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_provider_charge_can_cover_unknown_tokens_and_a_free_response_has_a_price() {
        let volume = Parts {
            input: 5,
            read: 8,
            ..Parts::default()
        };
        let mut day = Day::default();
        day.record(15, volume, Some(0));
        assert_eq!(day.usd_nanos, Some(0));
        day.record(20, volume, None);
        day.record(1, volume, None);
        assert_eq!(day.covered, 15);
        assert_eq!(day.tokens, 36);
        assert_eq!(day.unpriced, volume);
        let mut week = Day::default();
        week.add(day);
        assert_eq!(week, day);
    }
}
