use std::fs;
use std::io::Write;

use milestokens::structs::Tokens;
use milestokens::{ClaudeCode, ClaudeScan};

/// Writes `files` (path under `projects/` -> lines) and scans them.
fn scan(files: &[(&str, &[&str])]) -> ClaudeScan {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("projects");
    for (rel, lines) in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = fs::File::create(&path).unwrap();
        for l in *lines {
            writeln!(f, "{l}").unwrap();
        }
    }
    ClaudeCode::new(vec![root]).load().unwrap()
}

fn line(extra: &str, msg_id: &str, req: &str, usage: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"2026-12-01T10:00:00.000Z","sessionId":"s1","requestId":"{req}"{extra},"message":{{"id":"{msg_id}","model":"claude-opus-5-5","usage":{usage}}}}}"#
    )
}

const U: &str = r#"{"input_tokens":3,"output_tokens":10,"cache_read_input_tokens":100,"cache_creation_input_tokens":20,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":20}}"#;

#[test]
fn content_blocks_and_copies_collapse_on_message_and_request() {
    let a = line("", "m1", "r1", U);
    let s = scan(&[("p/s1.jsonl", &[&a, &a]), ("p/s2.jsonl", &[&a])]);
    assert_eq!(s.records.len(), 1);
    assert_eq!(s.stats.duplicates, 2);
    assert_eq!(
        s.records[0].tokens,
        Tokens {
            input: 3,
            output: 10,
            cache_read: 100,
            cache_write_5m: 0,
            cache_write_1h: 20
        }
    );
}

#[test]
fn sidechain_replay_of_a_parent_message_is_dropped() {
    let parent = line("", "m1", "r1", U);
    let replay = line(r#","isSidechain":true"#, "m1", "r2", U);
    let own = line(r#","isSidechain":true"#, "m2", "r3", U);
    let s = scan(&[
        ("p/s1.jsonl", &[&parent]),
        ("p/s1/subagents/a.jsonl", &[&replay, &own]),
    ]);
    assert_eq!(s.stats.sidechain_replays, 1);
    assert_eq!(
        s.records.len(),
        2,
        "the sidechain's own response still counts"
    );
}

#[test]
fn survivor_prefers_main_thread_then_larger_total() {
    let side = line(r#","isSidechain":true"#, "m1", "r1", U);
    let big = r#"{"input_tokens":3,"output_tokens":99,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}"#;
    let main_small = line("", "m1", "r1", U);
    let main_big = line("", "m1", "r1", big);
    let s = scan(&[("p/s1.jsonl", &[&side, &main_small, &main_big])]);
    assert_eq!(s.records.len(), 1);
    assert_eq!(s.records[0].tokens.output, 99);
    assert_eq!(
        s.records[0].tokens.cache_write_5m, 20,
        "no split: all cache writes are five-minute writes"
    );
}

#[test]
fn explicit_nulls_reject_and_missing_fields_do_not() {
    let null_req = line("", "m1", "r1", U).replace(r#""requestId":"r1""#, r#""requestId":null"#);
    let null_speed = line(
        "",
        "m2",
        "r2",
        &U.replace(r#""input_tokens":3"#, r#""input_tokens":3,"speed":null"#),
    );
    let no_req = line("", "m3", "r3", U).replace(r#","requestId":"r3""#, "");
    let s = scan(&[("p/s1.jsonl", &[&null_req, &null_speed, &no_req, &no_req])]);
    assert_eq!(s.stats.rejected_null, 2);
    assert_eq!(
        s.records.len(),
        1,
        "without requestId, copies collapse on message, session and counts"
    );
}

#[test]
fn advisor_iterations_count_under_their_own_model_with_summed_splits() {
    let u = r#"{"input_tokens":4,"output_tokens":700,"cache_read_input_tokens":483405,"cache_creation_input_tokens":12323,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":11142},"iterations":[{"type":"message","input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":11142}},{"type":"advisor_message","model":"claude-fable-5-2","input_tokens":77025,"output_tokens":500,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},{"type":"message","input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":1181,"ephemeral_1h_input_tokens":0}}]}"#;
    let s = scan(&[("p/s1.jsonl", &[&line("", "m1", "r1", u)])]);
    assert_eq!(s.stats.advisor_calls, 1);
    assert_eq!(s.records.len(), 2);
    let adv = s
        .records
        .iter()
        .find(|r| r.model == "claude-fable-5-2")
        .unwrap();
    assert_eq!((adv.tokens.input, adv.tokens.output), (77025, 500));
    let main = s
        .records
        .iter()
        .find(|r| r.model == "claude-opus-5-5")
        .unwrap();
    assert_eq!(
        (main.tokens.cache_write_5m, main.tokens.cache_write_1h),
        (1181, 11142)
    );
}

#[test]
fn message_iterations_with_full_counts_are_separate_calls() {
    let u = r#"{"input_tokens":4,"output_tokens":30,"cache_read_input_tokens":150,"cache_creation_input_tokens":12,"iterations":[{"type":"message","input_tokens":2,"output_tokens":10,"cache_read_input_tokens":50,"cache_creation_input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":2,"ephemeral_1h_input_tokens":0}},{"type":"message","input_tokens":2,"output_tokens":20,"cache_read_input_tokens":100,"cache_creation_input_tokens":10,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":10}}]}"#;
    let s = scan(&[("p/s1.jsonl", &[&line("", "m1", "r1", u)])]);
    let calls: Vec<_> = s
        .records
        .iter()
        .map(|r| (r.tokens.total(), r.tokens.cache_write_1h))
        .collect();
    assert_eq!(calls, [(64, 0), (132, 10)]);
}

#[test]
fn agent_progress_wrappers_are_read() {
    // Shape taken from ccusage's claude load tests: requestId sits on the inner envelope.
    let p = r#"{"type":"progress","sessionId":"s1","data":{"type":"agent_progress","message":{"type":"assistant","timestamp":"2026-01-02T10:00:00Z","requestId":"req-a","message":{"id":"msg-a","model":"claude-haiku-5-5","usage":{"input_tokens":100,"output_tokens":1,"iterations":[{"type":"advisor_message","model":"claude-fable-5-2","input_tokens":10,"output_tokens":2}]}}}}}"#;
    let s = scan(&[("p/s1.jsonl", &[p])]);
    assert_eq!(s.records.len(), 2);
    assert!(
        s.records
            .iter()
            .any(|r| r.model == "claude-haiku-5-5" && r.tokens.total() == 101)
    );
    assert!(
        s.records
            .iter()
            .any(|r| r.model == "claude-fable-5-2" && r.tokens.total() == 12)
    );
}

#[test]
fn synthetic_zero_token_records_are_skipped() {
    let z = line("", "m1", "r1", r#"{"input_tokens":0,"output_tokens":0}"#);
    let s = scan(&[("p/s1.jsonl", &[&z])]);
    assert!(s.records.is_empty());
    assert_eq!(s.stats.empty, 1);
}

#[test]
fn malformed_lines_are_counted_and_skipped() {
    let good = line("", "m1", "r1", U);
    let s = scan(&[("p/s1.jsonl", &[r#"{"usage": broken"#, &good])]);
    assert_eq!(s.stats.unparsable, 1);
    assert_eq!(s.records.len(), 1);
}
