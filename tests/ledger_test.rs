use milestokens::structs::{Bucket, Daily, Tokens};
use milestokens::{Ledger, Ledgers, Merge};

const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// (date, model, input tokens, usd)
fn daily(rows: &[(&str, &str, u64, Option<f64>)]) -> Daily {
    let mut d = Daily::new();
    for &(date, model, input, usd) in rows {
        d.entry(date.into())
            .or_default()
            .entry("claude-code".into())
            .or_default()
            .insert(
                model.into(),
                Bucket {
                    tokens: Tokens {
                        input,
                        ..Tokens::default()
                    },
                    requests: 1,
                    usd,
                },
            );
    }
    d
}

fn line(l: &Ledger, date: &str) -> (u64, Option<f64>, String) {
    let day = l.days().find(|d| d.date.to_string() == date).unwrap();
    let b = day.usage["claude-code"].values().next().unwrap();
    (b.tokens.input, b.usd, day.prices.clone())
}

#[test]
fn merge_appends_new_days_and_never_shrinks_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Ledger::open(dir.path().join("a.jsonl")).unwrap();
    l.merge(
        &daily(&[
            ("2026-11-01", "opus", 100, Some(1.0)),
            ("2026-11-02", "opus", 100, Some(1.0)),
            ("2026-11-03", "opus", 100, Some(1.0)),
            ("2026-11-04", "opus", 100, Some(1.0)),
            ("2026-11-06", "late", 100, None),
        ]),
        OLD,
    );
    let m = l.merge(
        &daily(&[
            ("2026-11-02", "opus", 100, Some(2.0)),
            ("2026-11-03", "opus", 50, Some(0.5)),
            ("2026-11-04", "opus", 150, Some(1.5)),
            ("2026-11-05", "opus", 10, Some(0.1)),
            ("2026-11-06", "late", 100, Some(0.5)),
        ]),
        NEW,
    );
    assert_eq!(
        m,
        Merge {
            added: 1,
            updated: 2,
            unchanged: 1,
            kept: 1
        }
    );
    let old = || "aaaaaaaaaaaa".to_owned();
    let new = || "bbbbbbbbbbbb".to_owned();
    assert_eq!(
        line(&l, "2026-11-01"),
        (100, Some(1.0), old()),
        "not in the scan"
    );
    assert_eq!(
        line(&l, "2026-11-02"),
        (100, Some(1.0), old()),
        "same counts: value locked"
    );
    assert_eq!(
        line(&l, "2026-11-03"),
        (100, Some(1.0), old()),
        "pruned logs"
    );
    assert_eq!(line(&l, "2026-11-04"), (150, Some(1.5), new()), "grew");
    assert_eq!(line(&l, "2026-11-05"), (10, Some(0.1), new()), "new day");
    assert_eq!(
        line(&l, "2026-11-06"),
        (100, Some(0.5), new()),
        "priced late"
    );
}

#[test]
fn unchanged_content_is_not_rewritten_and_a_corrupt_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Ledger::path_for(dir.path(), "../x").is_err());
    let path = Ledger::path_for(dir.path(), "laptop").unwrap();
    let scan = daily(&[
        ("2026-11-02", "opus", 7, Some(0.1234567)),
        ("2026-11-01", "opus", 5, Some(1.0)),
    ]);

    let mut l = Ledger::open(&path).unwrap();
    l.merge(&scan, OLD);
    assert!(l.save().unwrap());
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text,
        concat!(
            r#"{"date":"2026-11-01","prices":"aaaaaaaaaaaa","usage":{"claude-code":{"opus":{"input":5,"output":0,"cache_read":0,"cache_write_5m":0,"cache_write_1h":0,"requests":1,"usd":1.0}}}}"#,
            "\n",
            r#"{"date":"2026-11-02","prices":"aaaaaaaaaaaa","usage":{"claude-code":{"opus":{"input":7,"output":0,"cache_read":0,"cache_write_5m":0,"cache_write_1h":0,"requests":1,"usd":0.123457}}}}"#,
            "\n"
        )
    );

    let mut again = Ledger::open(&path).unwrap();
    again.merge(&scan, NEW);
    assert!(!again.save().unwrap(), "same counts: nothing to write");

    std::fs::write(&path, format!("{text}{{\"date\":\"2026-11-0")).unwrap();
    assert!(Ledger::open(&path).is_err());
}

#[test]
fn every_device_adds_up() {
    let dir = tempfile::tempdir().unwrap();
    for (device, input, usd) in [("desk", 5, Some(1.0)), ("laptop", 7, Some(2.0))] {
        let mut l = Ledger::open(Ledger::path_for(dir.path(), device).unwrap()).unwrap();
        l.merge(
            &daily(&[
                ("2026-11-01", "opus", input, usd),
                ("2026-11-01", "mystery", 3, None),
            ]),
            OLD,
        );
        l.save().unwrap();
    }
    let all = Ledgers::load(dir.path()).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        all.daily()["2026-11-01"]["claude-code"]["opus"]
            .tokens
            .input,
        12
    );
    let t = all.totals();
    assert_eq!((t.tokens.input, t.requests, t.usd), (18, 4, 3.0));
    assert_eq!(t.unpriced_tokens, 6);
}

#[test]
fn sources_merge_on_their_own_so_pruned_claude_logs_keep_their_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Ledger::open(dir.path().join("a.jsonl")).unwrap();
    l.merge(&daily(&[("2026-11-01", "opus", 100, Some(1.0))]), OLD);
    // Claude's logs for the day were pruned to 60; Codex shows up with 50 (110 > 100 in all).
    let mut scan = daily(&[("2026-11-01", "opus", 60, Some(0.6))]);
    let codex = daily(&[("2026-11-01", "gpt", 50, Some(0.5))]);
    let codex = codex["2026-11-01"]["claude-code"].clone();
    scan.get_mut("2026-11-01")
        .unwrap()
        .insert("codex".into(), codex);
    let m = l.merge(&scan, NEW);
    assert_eq!(m.updated, 1);
    assert_eq!(
        line(&l, "2026-11-01"),
        (100, Some(1.0), "bbbbbbbbbbbb".into())
    );
    let day = l.days().next().unwrap();
    assert_eq!(day.usage["codex"]["gpt"].tokens.input, 50);
}
