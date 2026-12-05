use std::path::Path;
use std::process::Command;

use jiff::civil::date;
use milestokens::structs::{Bucket, Daily, Tokens};
use milestokens::{Checkout, CheckoutError, Pushed, Scan, update};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

/// A ledger line: one day of `opus` with `input` tokens worth `usd`.
fn line(day: &str, input: u64, usd: f64) -> String {
    format!(
        r#"{{"date":"{day}","prices":"aaaaaaaaaaaa","usage":{{"claude-code":{{"opus":{{"input":{input},"output":0,"cache_read":0,"cache_write_5m":0,"cache_write_1h":0,"requests":1,"usd":{usd:?}}}}}}}}}"#
    ) + "\n"
}

fn scan(rows: &[(&str, u64, f64)]) -> Scan {
    let mut days = Daily::new();
    for &(day, input, usd) in rows {
        let bucket = Bucket {
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            requests: 1,
            usd: Some(usd),
        };
        days.entry(day.into())
            .or_default()
            .entry("claude-code".into())
            .or_default()
            .insert("opus".into(), bucket);
    }
    Scan {
        days,
        prices_sha256: "b".repeat(64),
        prices_note: "prices: test".into(),
    }
}

/// Writes `files` in the clone `work` and pushes them to main.
fn commit(work: &Path, files: &[(&str, String)]) {
    for (path, text) in files {
        let path = work.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(work, &["add", "--all"]);
    git(work, &["commit", "--quiet", "-m", "other device"]);
    git(work, &["push", "--quiet", "origin", "HEAD:refs/heads/main"]);
}

#[test]
fn report_pushes_only_its_ledger_keeps_history_and_syncs_again_when_the_branch_moved() {
    // The only test in this binary, so no other thread reads the environment.
    for (k, v) in [
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@example.invalid"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@example.invalid"),
    ] {
        unsafe { std::env::set_var(k, v) };
    }
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let remote_s = remote.to_str().unwrap();
    git(
        tmp.path(),
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            remote_s,
        ],
    );
    let other = tmp.path().join("other");
    git(
        tmp.path(),
        &["clone", "--quiet", remote_s, other.to_str().unwrap()],
    );
    commit(
        &other,
        &[
            ("README.md", "hi\n".into()),
            ("milestokens/stats.svg", "drawn by the workflow".into()),
            ("milestokens/data/desk.jsonl", line("2026-11-01", 100, 1.0)),
            ("milestokens/data/laptop.jsonl", line("2026-11-01", 50, 0.5)),
        ],
    );
    let count = || {
        git(&remote, &["rev-list", "--count", "main"])
            .trim()
            .to_owned()
    };
    let show = |path: &str| git(&remote, &["show", &format!("main:{path}")]);

    // A reinstalled desk: its logs lack 11-01, which the repository's ledger still has.
    let mut desk = Checkout::new(remote_s, &tmp.path().join("cache"));
    let first = scan(&[("2026-11-02", 200, 2.0)]);
    let r = update::report(&mut desk, "desk", &first).unwrap();
    assert!(r.commit.is_some() && r.workflow_missing);
    assert_eq!((r.merge.added, r.ledgers), (1, 2));
    assert_eq!((r.totals.tokens.input, r.totals.usd), (350, 3.5));
    let again = update::report(&mut desk, "desk", &first).unwrap();
    assert_eq!(again.commit, None, "same content");
    assert_eq!(
        count(),
        "2",
        "one commit for the first report, none for the second"
    );
    assert_eq!(
        show("milestokens/data/desk.jsonl").lines().count(),
        2,
        "11-01 kept"
    );
    assert_eq!(show("milestokens/stats.svg"), "drawn by the workflow");
    assert_eq!(
        show("milestokens/data/laptop.jsonl"),
        line("2026-11-01", 50, 0.5)
    );

    // A phone pushes between the desk's sync and its push.
    let base = desk.sync().unwrap();
    git(&other, &["pull", "--quiet", "origin", "main"]);
    commit(
        &other,
        &[("milestokens/data/phone.jsonl", line("2026-11-02", 10, 0.1))],
    );
    let own = desk.folder().join("data/desk.jsonl");
    std::fs::write(&own, line("2026-11-03", 1, 0.0)).unwrap();
    let paths = ["milestokens/data/desk.jsonl"];
    assert_eq!(desk.publish(&base, &paths, "x").unwrap(), Pushed::Moved);
    let grown = scan(&[("2026-11-02", 300, 3.0)]);
    let r = update::report(&mut desk, "desk", &grown).unwrap();
    assert!(r.commit.is_some());
    assert_eq!((r.ledgers, r.totals.tokens.input), (3, 460));
    assert_eq!(count(), "4", "the phone's commit, then this report on top");

    // The workflow's step: every ledger in, both cards out.
    let out = tmp.path().join("cards");
    let drawn = update::render(&desk.folder().join("data"), &out, date(2026, 11, 2)).unwrap();
    assert_eq!((drawn.ledgers, drawn.totals.tokens.input), (3, 460));
    assert!(
        std::fs::read_to_string(out.join("daily.svg"))
            .unwrap()
            .starts_with("<svg")
    );

    // A clone whose origin is not the target is never reset.
    let clone = desk.dir().to_owned();
    git(&clone, &["remote", "set-url", "origin", "/nowhere"]);
    assert!(matches!(desk.sync(), Err(CheckoutError::Foreign { .. })));
    assert!(clone.join("milestokens/data/desk.jsonl").exists());
}
