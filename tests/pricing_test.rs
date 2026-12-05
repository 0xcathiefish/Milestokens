use jiff::civil::date;
use milestokens::structs::{Record, Source, Speed, Tokens};
use milestokens::{PriceCache, PriceTable, PricingError, Refresh};

/// Rows as LiteLLM lists them on 2026-12-05, plus a spec row and a malformed row.
const TABLE: &str = r#"{
  "sample_spec": {"input_cost_per_token": "cost per input token", "max_tokens": "LEGACY"},
  "broken": {"input_cost_per_token": null, "output_cost_per_token": 1e-6},
  "claude-opus-5-5": {"input_cost_per_token": 4e-06, "output_cost_per_token": 2e-05,
    "cache_read_input_token_cost": 2e-07, "cache_creation_input_token_cost": 5e-06,
    "cache_creation_input_token_cost_above_1hr": 8e-06, "input_cost_per_token_batches": 2e-06},
  "claude-haiku-5-5": {"input_cost_per_token": 1e-07, "output_cost_per_token": 5e-07,
    "cache_read_input_token_cost": 1e-08, "cache_creation_input_token_cost": 1.25e-07,
    "cache_creation_input_token_cost_above_1hr": 2e-07,
    "input_cost_per_token_above_100k_tokens": 5e-07, "output_cost_per_token_above_100k_tokens": 2.5e-06,
    "cache_read_input_token_cost_above_100k_tokens": 5e-08,
    "cache_creation_input_token_cost_above_100k_tokens": 6.25e-07,
    "cache_creation_input_token_cost_above_1hr_above_100k_tokens": 1e-06,
    "input_cost_per_token_above_100k_tokens_batches": 2.5e-07}
}"#;

fn tokens(input: u64, output: u64, cache_read: u64, w5: u64, w1: u64) -> Tokens {
    Tokens {
        input,
        output,
        cache_read,
        cache_write_5m: w5,
        cache_write_1h: w1,
    }
}

fn record(model: &str, tokens: Tokens) -> Record {
    Record {
        source: Source::ClaudeCode,
        timestamp: "2026-12-05T00:00:00Z".parse().unwrap(),
        model: model.into(),
        speed: Speed::Unspecified,
        tokens,
    }
}

#[test]
fn costs_match_what_claude_code_recorded() {
    let table = PriceTable::parse(TABLE.as_bytes()).unwrap();
    assert_eq!(table.len(), 2, "spec and malformed rows are skipped");
    // One session's opus usage and the costUSD Claude Code wrote for it.
    let t = tokens(2166, 26257, 4346169, 0, 96261);
    let usd = table.cost("claude-opus-5-5", &t).unwrap();
    assert!((usd - 2.1731258).abs() < 1e-6, "{usd}");

    let v = table.value(&[
        record("claude-opus-5-5-20261101", t),
        record("claude-unknown", tokens(5, 5, 0, 0, 0)),
    ]);
    assert!((v.usd - usd).abs() < 1e-12, "a dated name finds its model");
    assert_eq!((v.priced, v.unpriced, v.unpriced_tokens), (1, 1, 10));
}

#[test]
fn a_long_prompt_prices_the_whole_request_at_the_tier_rate() {
    let table = PriceTable::parse(TABLE.as_bytes()).unwrap();
    let at = |prompt| table.cost("claude-haiku-5-5", &tokens(prompt, 1000, 0, 0, 0));
    assert!((at(100_000).unwrap() - 0.0105).abs() < 1e-12);
    assert!((at(100_001).unwrap() - 0.0525005).abs() < 1e-12);
}

#[test]
fn a_download_with_the_cached_sha256_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let cache = PriceCache::new(dir.path());
    let ok = |s: &str| {
        let bytes = s.as_bytes().to_vec();
        move || Ok(bytes)
    };
    let mtime = || {
        std::fs::metadata(dir.path().join("prices.json"))
            .and_then(|m| m.modified())
            .unwrap()
    };

    let p = cache.refresh(date(2026, 12, 1), ok(TABLE)).unwrap();
    assert_eq!((p.refresh, p.since), (Refresh::Updated, date(2026, 12, 1)));
    let written = mtime();

    let p = cache.refresh(date(2026, 12, 2), ok(TABLE)).unwrap();
    assert_eq!(
        (p.refresh, p.since),
        (Refresh::Unchanged, date(2026, 12, 1))
    );
    assert_eq!(mtime(), written, "an unchanged table is not rewritten");

    for bad in [
        Err(PricingError::NoRows),
        Ok(b"<html>rate limited</html>".to_vec()),
    ] {
        let p = cache.refresh(date(2026, 12, 3), || bad).unwrap();
        assert_eq!(
            p.refresh,
            Refresh::Stale,
            "a failed download keeps the cache"
        );
        assert_eq!(p.table.len(), 2);
    }

    let other = TABLE.replace("2e-05", "3e-05");
    let p = cache.refresh(date(2026, 12, 4), ok(&other)).unwrap();
    assert_eq!((p.refresh, p.since), (Refresh::Updated, date(2026, 12, 4)));

    let empty = PriceCache::new(dir.path().join("none"));
    assert!(
        empty
            .refresh(date(2026, 12, 4), || Err(PricingError::NoRows))
            .is_err()
    );
}
