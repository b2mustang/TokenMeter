//! Published API list prices, for an estimate of what recorded requests would
//! have cost through the API. It is not a bill, and never a subscription cost.
//!
//! The prices are the standard ones for text tokens. Fast mode, service tiers,
//! batches, regions, tool fees, discounts and taxes are not in the records.
//! Sources, both read on `PRICES_CHECKED_ON`:
//! <https://platform.claude.com/docs/en/about-claude/pricing>
//! <https://developers.openai.com/api/docs/pricing>
use crate::storage::Provider;
use crate::usage::TokenCounts;

pub const PRICES_CHECKED_ON: &str = "2026-12-30";

/// Thousandths of a US dollar per million tokens. Tokens times such a price is
/// an exact number of billionths of a dollar, so nothing is rounded here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rates {
    input: i64,
    output: i64,
    cached: i64,
    /// The default cache duration: 5 minutes at Anthropic, 30 at OpenAI.
    write: i64,
    /// The long cache duration: 1 hour at Anthropic, 12 hours at OpenAI.
    write_long: i64,
}

struct Listed {
    model: &'static str,
    rates: Rates,
    /// Prices for the whole request when its input is larger than this.
    large: Option<(i64, Rates)>,
}

/// Every Claude model lists cache writes at 1.25 and 2 times the input price.
const fn claude(model: &'static str, input: i64, output: i64, cached: i64) -> Listed {
    Listed {
        model,
        rates: claude_rates(input, output, cached),
        large: None,
    }
}

const fn claude_rates(input: i64, output: i64, cached: i64) -> Rates {
    Rates {
        input,
        output,
        cached,
        write: input * 5 / 4,
        write_long: input * 2,
    }
}

/// From GPT-5.6 on, cache writes are listed at 1.25 and 2.5 times the input
/// price. Large requests pay double for input and 1.5 times for output.
const fn gpt(model: &'static str, input: i64, output: i64, cached: i64) -> Listed {
    let rates = Rates {
        input,
        output,
        cached,
        write: input * 5 / 4,
        write_long: input * 5 / 2,
    };
    Listed {
        model,
        rates,
        large: Some((272_000, large(rates))),
    }
}

/// Before GPT-5.6, a cache write costs the same as other input.
const fn gpt_free_writes(
    model: &'static str,
    input: i64,
    output: i64,
    cached: i64,
    has_large: bool,
) -> Listed {
    let rates = Rates {
        input,
        output,
        cached,
        write: input,
        write_long: input,
    };
    Listed {
        model,
        rates,
        large: if has_large {
            Some((272_000, large(rates)))
        } else {
            None
        },
    }
}

const fn large(rates: Rates) -> Rates {
    Rates {
        input: rates.input * 2,
        output: rates.output * 3 / 2,
        cached: rates.cached * 2,
        write: rates.write * 2,
        write_long: rates.write_long * 2,
    }
}

const CLAUDE: &[Listed] = &[
    claude("claude-fable-5-2", 8_000, 40_000, 200),
    claude("claude-mythos-5-2", 8_000, 40_000, 200),
    claude("claude-fable-5-1", 10_000, 50_000, 250),
    claude("claude-mythos-5-1", 10_000, 50_000, 250),
    claude("claude-fable-5", 10_000, 50_000, 1_000),
    claude("claude-mythos-5", 10_000, 50_000, 1_000),
    claude("claude-opus-5-6", 4_000, 20_000, 200),
    claude("claude-opus-5-5", 4_000, 20_000, 200),
    claude("claude-opus-5", 5_000, 25_000, 500),
    claude("claude-opus-4-8", 5_000, 25_000, 500),
    claude("claude-opus-4-7", 5_000, 25_000, 500),
    claude("claude-opus-4-6", 5_000, 25_000, 500),
    claude("claude-opus-4-5", 5_000, 25_000, 500),
    claude("claude-opus-4-1", 15_000, 75_000, 1_500),
    claude("claude-opus-4", 15_000, 75_000, 1_500),
    claude("claude-sonnet-5-6", 2_000, 10_000, 100),
    claude("claude-sonnet-5-5", 2_000, 10_000, 100),
    claude("claude-sonnet-5", 2_000, 10_000, 200),
    claude("claude-sonnet-4-6", 3_000, 15_000, 300),
    claude("claude-sonnet-4-5", 3_000, 15_000, 300),
    claude("claude-sonnet-4", 3_000, 15_000, 300),
    Listed {
        model: "claude-haiku-5-5",
        rates: claude_rates(100, 500, 10),
        large: Some((100_000, claude_rates(500, 2_500, 50))),
    },
    claude("claude-haiku-4-5", 1_000, 5_000, 100),
];

/// Models without a price for cached input, such as the pro models, are left
/// out. So are models that need special access.
const OPENAI: &[Listed] = &[
    gpt("gpt-6.3-astra", 8_000, 40_000, 400),
    gpt("gpt-6.2-astra", 8_000, 40_000, 400),
    gpt("gpt-6.2-sol", 2_000, 10_000, 100),
    gpt("gpt-6.1-sol", 2_000, 10_000, 100),
    gpt("gpt-6.1-terra", 1_000, 5_000, 50),
    gpt("gpt-6-astra", 10_000, 50_000, 1_000),
    gpt("gpt-6-sol", 2_000, 10_000, 200),
    gpt("gpt-6-luna", 100, 500, 10),
    gpt("gpt-5.6-sol", 5_000, 30_000, 500),
    gpt("gpt-5.6-terra", 2_000, 12_000, 200),
    gpt("gpt-5.6-luna", 200, 1_200, 20),
    gpt_free_writes("gpt-5.5", 5_000, 30_000, 500, true),
    gpt_free_writes("gpt-5.4", 2_500, 15_000, 250, true),
    gpt_free_writes("gpt-5.4-mini", 750, 4_500, 75, false),
    gpt_free_writes("gpt-5.4-nano", 200, 1_250, 20, false),
    gpt_free_writes("gpt-5.3-codex", 1_750, 14_000, 175, false),
    gpt_free_writes("gpt-5.2", 1_750, 14_000, 175, false),
    gpt_free_writes("gpt-5.1", 1_250, 10_000, 125, false),
    gpt_free_writes("gpt-4.1", 2_000, 8_000, 500, false),
    gpt_free_writes("gpt-4.1-mini", 400, 1_600, 100, false),
    gpt_free_writes("gpt-4o", 2_500, 10_000, 1_250, false),
    gpt_free_writes("gpt-4o-mini", 150, 600, 75, false),
];

/// The price list of a provider. Local runtimes have none.
fn listed(provider_key: &str) -> Option<&'static [Listed]> {
    if provider_key == Provider::ClaudeCode.key() {
        Some(CLAUDE)
    } else if provider_key == Provider::Codex.key() {
        Some(OPENAI)
    } else {
        None
    }
}

/// Drop a snapshot date: `-20251001` or `-2026-03-05`.
pub(crate) fn undated(model: &str) -> &str {
    for pattern in ["-dddddddd", "-dddd-dd-dd"] {
        let Some(start) = model.len().checked_sub(pattern.len()) else {
            continue;
        };
        let matches = |(byte, expected)| match expected {
            b'd' => u8::is_ascii_digit(&byte),
            _ => byte == expected,
        };
        if model.as_bytes()[start..]
            .iter()
            .copied()
            .zip(pattern.bytes())
            .all(matches)
        {
            return &model[..start];
        }
    }
    model
}

/// The estimate for a group of requests.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ListCost {
    /// Billionths of a US dollar, for the priced requests only.
    pub nano_usd: i128,
    pub priced: usize,
    /// Priced requests whose records leave out how long a cache write was kept,
    /// or whether there was one. They use the lowest price that fits.
    pub at_least: usize,
    /// Requests of an unlisted model, or without one of the counts.
    pub unpriced: usize,
}

impl ListCost {
    /// None for a provider without a price list.
    pub(crate) fn new(provider_key: &str) -> Option<Self> {
        listed(provider_key).map(|_| Self::default())
    }

    pub(crate) fn add(&mut self, provider_key: &str, model: Option<&str>, counts: &TokenCounts) {
        match estimate(provider_key, model, counts) {
            Some((nano_usd, exact)) => {
                self.nano_usd += nano_usd;
                self.priced += 1;
                self.at_least += usize::from(!exact);
            }
            None => self.unpriced += 1,
        }
    }
}

/// The price of one request, and whether the record settles it. Prices depend
/// on the size of each request, so sums of tokens cannot be priced.
fn estimate(provider_key: &str, model: Option<&str>, counts: &TokenCounts) -> Option<(i128, bool)> {
    let model = undated(model?);
    let entry = listed(provider_key)?.iter().find(|e| e.model == model)?;
    let input = counts.input_total?;
    let rates = match entry.large {
        Some((limit, large)) if input > limit => large,
        _ => entry.rates,
    };
    let written = counts.cache_write.unwrap_or(0);
    let long = counts.cache_write_1h.unwrap_or(0);
    let short = counts.cache_write_5m.unwrap_or(0);
    let exact = match counts.cache_write {
        Some(_) => written == short + long || rates.write == rates.write_long,
        None => rates.write == rates.input,
    };
    let parts = [
        (counts.input_uncached?, rates.input),
        (counts.cache_read?, rates.cached),
        (written - long, rates.write),
        (long, rates.write_long),
        (counts.output_total?, rates.output),
    ];
    let nano_usd = parts
        .iter()
        .map(|&(tokens, price)| i128::from(tokens) * i128::from(price))
        .sum();
    Some((nano_usd, exact))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{ReportedUsage, UsageSemantics, normalize};

    const CLAUDE_CODE: &str = "claude_code";
    const CODEX: &str = "codex";

    fn claude_counts(input: i64, cached: i64, short: i64, long: i64, output: i64) -> TokenCounts {
        let reported = ReportedUsage {
            input: Some(input),
            output: Some(output),
            cache_read: Some(cached),
            cache_write: Some(short + long),
            cache_write_5m: Some(short),
            cache_write_1h: Some(long),
            ..Default::default()
        };
        normalize(UsageSemantics::ClaudeV1, reported)
            .unwrap()
            .counts
    }

    fn codex_counts(input: i64, cached: i64, write: Option<i64>, output: i64) -> TokenCounts {
        let reported = ReportedUsage {
            input: Some(input),
            output: Some(output),
            cache_read: Some(cached),
            cache_write: write,
            ..Default::default()
        };
        normalize(UsageSemantics::CodexV1, reported).unwrap().counts
    }

    #[test]
    fn requests_cost_what_the_published_examples_say() {
        // Anthropic's worked example: 0.04 + 0.008 + 0.30 US dollars.
        let counts = claude_counts(10_000, 40_000, 0, 0, 15_000);
        assert_eq!(
            estimate(CLAUDE_CODE, Some("claude-opus-5-6"), &counts),
            Some((348_000_000, true))
        );
        // One million of each kind, in the order of Anthropic's table.
        for (kind, price) in [
            claude_counts(1_000_000, 0, 0, 0, 0),
            claude_counts(0, 0, 1_000_000, 0, 0),
            claude_counts(0, 0, 0, 1_000_000, 0),
            claude_counts(0, 1_000_000, 0, 0, 0),
            claude_counts(0, 0, 0, 0, 1_000_000),
        ]
        .iter()
        .zip([3_000, 3_750, 6_000, 300, 15_000])
        {
            let cost = estimate(CLAUDE_CODE, Some("claude-sonnet-4-6"), kind);
            assert_eq!(cost, Some((price * 1_000_000, true)));
        }
    }

    #[test]
    fn a_large_request_pays_the_large_price_for_everything() {
        let haiku = Some("claude-haiku-5-5");
        // Cached input counts towards the size.
        let at = claude_counts(10_000, 90_000, 0, 0, 1_000);
        let over = claude_counts(10_001, 90_000, 0, 0, 1_000);
        assert_eq!(
            estimate(CLAUDE_CODE, haiku, &at),
            Some((1_000_000 + 900_000 + 500_000, true))
        );
        assert_eq!(
            estimate(CLAUDE_CODE, haiku, &over),
            Some((5_000_500 + 4_500_000 + 2_500_000, true))
        );
        let sol = Some("gpt-6.2-sol");
        let at = codex_counts(272_000, 200_000, Some(0), 1_000);
        let over = codex_counts(272_001, 200_000, Some(0), 1_000);
        assert_eq!(
            estimate(CODEX, sol, &at),
            Some((144_000_000 + 20_000_000 + 10_000_000, true))
        );
        assert_eq!(
            estimate(CODEX, sol, &over),
            Some((288_004_000 + 40_000_000 + 15_000_000, true))
        );
        // A model with one price keeps it.
        let codex = estimate(CODEX, Some("gpt-5.3-codex"), &over);
        assert_eq!(codex, Some((126_001_750 + 35_000_000 + 14_000_000, true)));
    }

    #[test]
    fn a_record_that_leaves_the_cache_price_open_gets_the_lowest_one() {
        let sol = Some("gpt-6.2-sol");
        // Codex does not say how long a write was kept: 30 minutes or 12 hours.
        let written = codex_counts(1_000, 0, Some(400), 0);
        assert_eq!(
            estimate(CODEX, sol, &written),
            Some((1_200_000 + 1_000_000, false))
        );
        // Older records do not say whether anything was written.
        let silent = codex_counts(1_000, 0, None, 0);
        assert_eq!(estimate(CODEX, sol, &silent), Some((2_000_000, false)));
        // It makes no difference where writes cost the same as other input.
        for counts in [&written, &silent] {
            let cost = estimate(CODEX, Some("gpt-5.4"), counts);
            assert_eq!(cost, Some((2_500_000, true)));
        }
        let mut unsplit = claude_counts(0, 0, 400, 0, 0);
        unsplit.cache_write_5m = None;
        unsplit.cache_write_1h = None;
        let cost = estimate(CLAUDE_CODE, Some("claude-opus-5"), &unsplit);
        assert_eq!(cost, Some((2_500_000, false)));
    }

    #[test]
    fn only_a_listed_model_with_every_count_has_a_price() {
        let counts = claude_counts(1, 1, 1, 1, 1);
        let priced = |provider, model| estimate(provider, model, &counts).is_some();
        assert!(priced(CLAUDE_CODE, Some("claude-haiku-4-5")));
        assert!(priced(CLAUDE_CODE, Some("claude-haiku-4-5-20251001")));
        assert!(priced(CLAUDE_CODE, Some("claude-opus-4-20250514")));
        assert!(priced(CODEX, Some("gpt-5.4-2026-03-05")));
        for unlisted in [
            "claude-opus-9",
            "claude-opus-4-6-extra",
            "claude-opus",
            "-20251001",
            "",
            // Other platforms set their own prices.
            "anthropic.claude-opus-4-6-v1",
            "gpt-5.4",
        ] {
            assert!(!priced(CLAUDE_CODE, Some(unlisted)), "{unlisted}");
        }
        assert!(!priced(CLAUDE_CODE, None));
        assert!(!priced("ollama", Some("claude-haiku-4-5")));
        for hide in [
            |c: &mut TokenCounts| c.output_total = None,
            |c: &mut TokenCounts| c.cache_read = None,
            |c: &mut TokenCounts| c.input_uncached = None,
            |c: &mut TokenCounts| c.input_total = None,
        ] {
            let mut partial = counts;
            hide(&mut partial);
            assert_eq!(
                estimate(CLAUDE_CODE, Some("claude-haiku-4-5"), &partial),
                None
            );
        }
    }

    #[test]
    fn the_lists_are_consistent() {
        for list in [CLAUDE, OPENAI] {
            for (index, entry) in list.iter().enumerate() {
                assert_eq!(undated(entry.model), entry.model);
                assert!(list[..index].iter().all(|e| e.model != entry.model));
                for rates in [Some(entry.rates), entry.large.map(|l| l.1)]
                    .into_iter()
                    .flatten()
                {
                    // "At least" relies on this order.
                    assert!(rates.cached > 0 && rates.cached < rates.input);
                    assert!(rates.input <= rates.write && rates.write <= rates.write_long);
                    assert!(rates.output > rates.input);
                }
            }
        }
    }
}
