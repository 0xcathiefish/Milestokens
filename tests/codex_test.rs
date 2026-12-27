use std::fs;
use std::io::Write;

use milestokens::structs::Tokens;
use milestokens::{Codex, CodexScan};

/// Writes `files` (path under the Codex home -> lines) and scans them.
fn scan(files: &[(&str, &[String])]) -> CodexScan {
    let dir = tempfile::tempdir().unwrap();
    for (rel, lines) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = fs::File::create(&path).unwrap();
        for l in *lines {
            writeln!(f, "{l}").unwrap();
        }
    }
    Codex::new(vec![dir.path().to_path_buf()]).load().unwrap()
}

fn usage(input: u64, cached: u64, output: u64) -> String {
    format!(
        r#"{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output},"total_tokens":{}}}"#,
        input + output
    )
}

/// The first line of a rollout started at `10:<min>`.
fn meta(min: u32, id: &str, extra: &str) -> String {
    format!(
        r#"{{"timestamp":"2026-12-01T10:{min:02}:00Z","type":"session_meta","payload":{{"id":"{id}"{extra}}}}}"#
    )
}

fn turn(model: &str) -> String {
    format!(
        r#"{{"timestamp":"2026-12-01T10:00:00Z","type":"turn_context","payload":{{"model":"{model}"}}}}"#
    )
}

/// A snapshot at `10:<min>`: the request `last` and the running total `total`.
fn count(min: u32, last: &str, total: &str) -> String {
    format!(
        r#"{{"timestamp":"2026-12-01T10:{min:02}:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"last_token_usage":{last},"total_token_usage":{total}}}}}}}"#
    )
}

fn record(min: u32, thread: &str, id: &str, u: &str) -> String {
    format!(
        r#"{{"timestamp":"2026-12-01T10:{min:02}:00Z","type":"token_usage_record","payload":{{"thread_id":"{thread}","response_id":"{id}","usage":{u}}}}}"#
    )
}

fn totals(s: &CodexScan) -> Vec<u64> {
    s.records.iter().map(|r| r.tokens.total()).collect()
}

#[test]
fn requests_come_from_advancing_snapshots_and_records_are_not_counted_again() {
    let a = usage(1000, 900, 50);
    let b = usage(300, 200, 20);
    let ab = usage(1300, 1100, 70);
    let s = scan(&[(
        "sessions/2026/12/01/r.jsonl",
        &[
            meta(0, "t1", ""),
            turn("gpt-6.3-astra"),
            record(1, "t1", "resp1", &a),
            count(1, &a, &a),
            // the same snapshot again, e.g. after a rate-limit update: nothing new
            count(2, &a, &a),
            record(3, "t1", "resp2", &b),
            count(3, &b, &ab),
        ],
    )]);
    assert_eq!(totals(&s), [1050, 320]);
    assert_eq!(s.records[0].model, "gpt-6.3-astra");
    // input_tokens includes the cached tokens
    assert_eq!(
        s.records[0].tokens,
        Tokens {
            input: 100,
            output: 50,
            cache_read: 900,
            ..Tokens::default()
        }
    );
}

#[test]
fn compaction_counts_once_and_archived_copies_collapse() {
    let a = usage(1000, 0, 50);
    let c = usage(5000, 0, 400);
    let lines = [
        meta(0, "t1", ""),
        count(1, &a, &a),
        // remote compaction: a record with no snapshot covering it, then its marker
        record(2, "t1", "cmp1", &c),
        r#"{"timestamp":"2026-12-01T10:02:01Z","type":"compacted","payload":{"compaction_response_id":"cmp1"}}"#.to_owned(),
    ];
    let s = scan(&[
        ("sessions/2026/12/01/r.jsonl", &lines),
        ("archived_sessions/r.jsonl", &lines),
    ]);
    assert_eq!(totals(&s), [1050, 5400]);
    assert_eq!(s.stats.duplicates, 2);
}

#[test]
fn a_subagent_skips_the_parent_history_it_starts_with() {
    let a = usage(1000, 100, 200);
    let b = usage(500, 50, 100);
    let ab = usage(1500, 150, 300);
    let own = usage(100, 10, 20);
    let s = scan(&[
        (
            "sessions/2026/12/01/parent.jsonl",
            &[meta(0, "p1", ""), count(1, &a, &a), count(2, &b, &ab)],
        ),
        (
            "sessions/2026/12/01/child.jsonl",
            &[
                meta(
                    3,
                    "c1",
                    r#","source":{"subagent":{"thread_spawn":{"parent_thread_id":"p1"}}}"#,
                ),
                // the parent's history, copied under the fork's timestamps
                count(3, &a, &a),
                count(3, &b, &ab),
                count(4, &own, &own),
            ],
        ),
    ]);
    let mut t = totals(&s);
    t.sort();
    assert_eq!(t, [120, 600, 1200]);
    assert_eq!(s.stats.replayed, 2);
}
