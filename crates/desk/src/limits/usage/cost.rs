//! Prices are local, explicit and model-specific. Never substitute a
//! subscription price or use the price of uncached input for cache hits.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rate {
    pub(super) agent: String,
    pub(super) model: String,
    pub(super) currency: String,
    /// Millionths of a currency unit per million tokens.
    /// Input, output, cached input, cache creation. Missing means unknown.
    prices: [Option<u64>; 4],
}

fn price(input: &str) -> Option<u64> {
    let s = input.trim();
    if s.is_empty() || s.len() > 16 {
        return None;
    }
    let (whole, frac) = s.split_once(['.', ',']).unwrap_or((s, ""));
    if whole.is_empty()
        || frac.len() > 6
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let base = whole.parse::<u64>().ok()?.checked_mul(1_000_000)?;
    let part = if frac.is_empty() {
        0
    } else {
        frac.parse::<u64>().ok()? * 10u64.pow(6 - frac.len() as u32)
    };
    base.checked_add(part)
}

fn decimal(micros: u128) -> String {
    let mut value = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
    while value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.pop();
    }
    value
}

/// Multiply a token count by a per-million rate before rounding.
fn money(currency: &str, tiny: u128) -> String {
    let cost = if (1..1_000_000).contains(&tiny) {
        "<0.000001".into()
    } else {
        decimal(tiny.saturating_add(500_000) / 1_000_000)
    };
    format!("{currency} {cost}")
}

impl Rate {
    pub(super) fn parse(agent: &str, model: &str, values: [String; 5]) -> Option<Self> {
        let currency = values[0].trim().to_ascii_uppercase();
        if model.is_empty()
            || currency.len() != 3
            || !currency.bytes().all(|b| b.is_ascii_uppercase())
        {
            return None;
        }
        let mut prices = [None; 4];
        for (rate, field) in prices.iter_mut().zip(&values[1..]) {
            if !field.trim().is_empty() {
                *rate = Some(price(field)?);
            }
        }
        prices.iter().any(Option::is_some).then(|| Self {
            agent: agent.to_owned(),
            model: model.to_owned(),
            currency,
            prices,
        })
    }

    pub(super) fn values(&self) -> [String; 5] {
        std::array::from_fn(|i| {
            if i == 0 {
                self.currency.clone()
            } else {
                self.prices[i - 1]
                    .map(|n| decimal(n.into()))
                    .unwrap_or_default()
            }
        })
    }

    pub(super) fn matches(&self, agent: &str, model: &str) -> bool {
        !model.is_empty() && self.agent == agent && self.model == model
    }
}

pub(super) fn details(day: Day, rate: Option<&Rate>) -> Vec<String> {
    let mut lines = vec![];
    let mut missing = day.tokens.saturating_sub(day.covered);
    if let Some(known) = day.usd_nanos {
        let charge = money("USD", u128::from(known) * 1000);
        lines.push(format!("{} · {charge}", tr::COST_REPORTED.get()));
    }
    if let Some(r) =
        rate.filter(|r| r.currency.len() == 3 && r.currency.bytes().all(|b| b.is_ascii_uppercase()))
    {
        let u = day.unpriced;
        let mut total = 0u128;
        let mut tokens = 0;
        for (amount, value) in [u.input, u.output, u.read, u.write]
            .into_iter()
            .zip(r.prices)
        {
            if let Some(price) = value {
                total = total.saturating_add(u128::from(amount) * u128::from(price));
                tokens = u64::saturating_add(tokens, amount);
            }
        }
        if tokens > 0 && tokens <= missing {
            missing -= tokens;
            let charge = money(&r.currency, total);
            lines.push(format!("{} · {charge}", tr::COST_ESTIMATE.get()));
        }
    }
    if lines.is_empty() {
        lines.push(tr::COST_UNKNOWN.get().into());
    } else if missing != 0 {
        lines.push(format!("{} · {}", tr::COST_UNPRICED.get(), digits(missing)));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::usage::Parts;

    #[test]
    fn rates_accept_explicit_zero_and_decimal_commas_but_never_fill_missing_prices() {
        let parse = |fields: [&str; 5]| Rate::parse("claude", "shop", fields.map(String::from));
        let rate = parse(["eur", "0", "0,01", "", "1.234567"]).unwrap();
        assert_eq!(rate.values(), ["EUR", "0", "0.01", "", "1.234567"]);
        assert!(parse(["USD", "", "", "", ""]).is_none());
        assert!(parse(["USD", "-1", "", "", ""]).is_none());
        assert!(parse(["USD", "0.0000001", "", "", ""]).is_none());
        assert!(parse(["EUR", "1e5", "", "", ""]).is_none());
        assert!(parse(["$", "3", "", "", ""]).is_none());
        assert!(!rate.matches("codex", "shop"));
        assert!(!rate.matches("claude", "site"));
        assert_eq!(money("EUR", 1), "EUR <0.000001");
        let text = serde_json::to_string(&rate).unwrap();
        assert_eq!(serde_json::from_str::<Rate>(&text).unwrap(), rate);
    }

    #[test]
    fn billed_and_estimated_tokens_are_disjoint_and_partial_prices_keep_an_unknown_remainder() {
        let mut day = Day::default();
        let usage = Parts {
            input: 1_000_000,
            output: 500_000,
            read: 7,
            write: 0,
        };
        day.record(usage.total(), usage, Some(12_000_000));
        day.record(usage.total(), usage, None);
        let rate = Rate::parse(
            "claude",
            "shop",
            ["EUR", "2", "3", "", ""].map(String::from),
        )
        .unwrap();
        let lines = details(day, Some(&rate));
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0].ends_with("USD 0.012")
                && lines[1].ends_with("EUR 3.5")
                && lines[2].ends_with("· 7")
        );
        assert_eq!(details(day, None).len(), 2);
        let free = Rate::parse(
            "claude",
            "shop",
            ["USD", "0", "0", "0", ""].map(String::from),
        )
        .unwrap();
        assert!(details(day, Some(&free))[1].ends_with("USD 0"));
        assert_eq!(details(Day::default(), None), [tr::COST_UNKNOWN.get()]);
    }
}
