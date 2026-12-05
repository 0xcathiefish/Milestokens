use milestokens::DailyReport;
use milestokens::structs::{Record, Source, Speed, Tokens};

fn rec(ts: &str, model: &str, speed: Speed, input: u64) -> Record {
    Record {
        source: Source::ClaudeCode,
        timestamp: ts.parse().unwrap(),
        model: model.to_owned(),
        speed,
        tokens: Tokens {
            input,
            ..Tokens::default()
        },
    }
}

#[test]
fn days_are_cut_at_utc_midnight_whatever_offset_the_log_used() {
    let mut r = DailyReport::new();
    r.add(&[
        rec(
            "2026-12-01T23:59:59Z",
            "claude-opus-5-5",
            Speed::Standard,
            1,
        ),
        rec(
            "2026-12-02T07:30:00+08:00",
            "claude-opus-5-5",
            Speed::Standard,
            2,
        ),
        rec(
            "2026-12-02T00:00:00Z",
            "claude-opus-5-5",
            Speed::Standard,
            4,
        ),
    ]);
    assert_eq!(
        r.days()["2026-12-01"]["claude-code"]["claude-opus-5-5"]
            .tokens
            .input,
        3
    );
    assert_eq!(
        r.days()["2026-12-02"]["claude-code"]["claude-opus-5-5"]
            .tokens
            .input,
        4
    );
}

#[test]
fn buckets_sum_per_model_with_fast_and_standard_together() {
    let mut r = DailyReport::new();
    r.add(&[
        rec(
            "2026-12-01T01:00:00Z",
            "claude-opus-5-5",
            Speed::Standard,
            5,
        ),
        rec(
            "2026-12-01T02:00:00Z",
            "claude-opus-5-5",
            Speed::Standard,
            7,
        ),
        rec("2026-12-01T03:00:00Z", "claude-opus-5-5", Speed::Fast, 1),
    ]);
    let models = &r.days()["2026-12-01"]["claude-code"];
    assert_eq!(models.len(), 1);
    assert_eq!(models["claude-opus-5-5"].tokens.input, 13);
    assert_eq!(models["claude-opus-5-5"].requests, 3);
}
