//! Claude Code transcripts: `<root>/projects/**/*.jsonl`, where the roots are the comma-separated
//! paths in `CLAUDE_CONFIG_DIR`, or else `~/.config/claude` and `~/.claude`.
//!
//! The rules follow the Claude adapter of ccusage (MIT, <https://github.com/ccusage/ccusage>,
//! `rust/adapters/claude`):
//!
//! * A usage record is any line whose `message.usage` is an object, or an AgentProgress line
//!   carrying one under `data.message.message`.
//! * An explicit `null` in a field that is read (`sessionId`, `requestId`, `version`, `costUSD`,
//!   `isApiErrorMessage`, message `id` / `model`, usage `speed` / `cache_read_input_tokens` /
//!   `cache_creation_input_tokens`) rejects the record: Claude Code writes those for synthetic
//!   error and interrupt records. Records with no tokens at all are dropped too.
//! * Claude Code writes one line per content block and can copy a response into several
//!   transcripts. Records with a `requestId` collapse on (message id, request id) across all
//!   files. Without one they collapse on message id, session and the input / cache counts every
//!   block repeats, a simplification of ccusage's `parentUuid` chain rule.
//! * A sidechain transcript can replay a parent message under a new request id. When the same
//!   session has a non-sidechain copy of a message id, the sidechain copies are dropped.
//! * Among duplicates the survivor is the main-thread copy, then the larger token total, then
//!   fast over standard over unspecified speed, then the copy with a cache TTL split, then the
//!   one with a recorded `costUSD`. Ties keep the first seen, files in path order.
//! * Advisor calls are `usage.iterations` entries of type `advisor_message`. The top-level usage
//!   covers only the main model, so each advisor iteration is an extra record under its own
//!   model. Other iteration types are already in the top-level totals.
//! * The cache-write TTL split comes from the `message` iterations when every one of them has
//!   it (in advisor turns the top-level split covers only the first), else from the top-level
//!   `cache_creation`. Without any split, all cache writes count as five-minute writes.
//! * A response with two or more `message` iterations (server-side tool turns) made one API call
//!   per iteration, and the top-level usage is their sum. When every such iteration carries its
//!   own counts and TTL split, each becomes its own record, so long-context price tiers are
//!   judged per call rather than on the sum.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use tracing::{debug, warn};

use crate::structs::{Record, Source, Speed, Tokens};

#[derive(Debug, thiserror::Error)]
pub enum ClaudeError {
    #[error("cannot read Claude Code transcripts in {path}")]
    ReadRoot {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// What a scan saw.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScanStats {
    pub files: usize,
    pub lines: usize,
    pub unreadable: usize,
    pub unparsable: usize,
    pub rejected_null: usize,
    pub candidates: usize,
    pub sidechain_replays: usize,
    pub duplicates: usize,
    pub advisor_calls: usize,
    pub empty: usize,
}

#[derive(Debug, Default)]
pub struct ClaudeScan {
    pub records: Vec<Record>,
    pub stats: ScanStats,
}

/// Reader of the Claude Code transcripts under a set of `projects` directories.
#[derive(Debug, Clone)]
pub struct ClaudeCode {
    roots: Vec<PathBuf>,
}

impl ClaudeCode {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self { roots }
    }

    /// The `projects` directories of `CLAUDE_CONFIG_DIR`, or of the default config locations.
    pub fn discover() -> Self {
        let bases: Vec<PathBuf> = match std::env::var("CLAUDE_CONFIG_DIR") {
            Ok(v) if !v.trim().is_empty() => v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect(),
            _ => home_dir()
                .map(|h| vec![h.join(".config").join("claude"), h.join(".claude")])
                .unwrap_or_default(),
        };
        Self::new(
            bases
                .into_iter()
                .map(|b| b.join("projects"))
                .filter(|p| p.is_dir())
                .collect(),
        )
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Reads every transcript and returns the deduplicated usage records.
    pub fn load(&self) -> Result<ClaudeScan, ClaudeError> {
        let mut stats = ScanStats::default();
        let mut cands = Vec::new();
        for root in &self.roots {
            let mut files = Vec::new();
            fs::read_dir(root).map_err(|source| ClaudeError::ReadRoot {
                path: root.clone(),
                source,
            })?;
            walk_jsonl(root, &mut files, &mut stats);
            files.sort_by_key(|p| p.to_string_lossy().into_owned());
            for file in files {
                stats.files += 1;
                let session = path_session(root, &file);
                read_file(&file, &session, &mut cands, &mut stats);
            }
        }
        stats.candidates = cands.len();
        let records = dedupe(cands, &mut stats);
        debug!(?stats, "claude code scan");
        Ok(ClaudeScan { records, stats })
    }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn walk_jsonl(dir: &Path, out: &mut Vec<PathBuf>, stats: &mut ScanStats) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(error) => {
            warn!(path = %dir.display(), %error, "skipping unreadable directory");
            stats.unreadable += 1;
            return;
        }
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            walk_jsonl(&path, out, stats);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            out.push(path);
        }
    }
}

/// The session directory for nested files (`<project>/<session>/.../x.jsonl`), the file stem for
/// flat ones (`<project>/<session>.jsonl`).
fn path_session(root: &Path, file: &Path) -> String {
    let rel: Vec<_> = file
        .strip_prefix(root)
        .unwrap_or(file)
        .components()
        .collect();
    if rel.len() > 2 {
        rel[1].as_os_str().to_string_lossy().into_owned()
    } else {
        file.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

// ----------------------------------------------------------------------------- wire format

/// Distinguishes a missing field (`None`) from an explicit null (`Some(None)`).
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(rename = "sessionId", default, deserialize_with = "nullable")]
    session_id: Option<Option<String>>,
    #[serde(rename = "requestId", default, deserialize_with = "nullable")]
    request_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    version: Option<Option<IgnoredAny>>,
    #[serde(rename = "costUSD", default, deserialize_with = "nullable")]
    cost_usd: Option<Option<IgnoredAny>>,
    #[serde(rename = "isApiErrorMessage", default, deserialize_with = "nullable")]
    is_api_error: Option<Option<IgnoredAny>>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: Option<bool>,
    #[serde(default)]
    message: Option<Message>,
    /// AgentProgress wrapper; kept loose so unrelated shapes never fail the line.
    #[serde(default)]
    data: Option<Value>,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default, deserialize_with = "nullable")]
    id: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    model: Option<Option<String>>,
    #[serde(default)]
    usage: Option<Value>,
}

fn is_null(v: &Value, key: &str) -> bool {
    matches!(v.get(key), Some(Value::Null))
}

fn count(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn split(v: &Value) -> Option<(u64, u64)> {
    let cc = v.get("cache_creation")?;
    if !cc.is_object() {
        return None;
    }
    Some((
        count(cc, "ephemeral_5m_input_tokens"),
        count(cc, "ephemeral_1h_input_tokens"),
    ))
}

fn message_iterations(u: &Value) -> Vec<&Value> {
    u.get("iterations")
        .and_then(Value::as_array)
        .map(|its| {
            its.iter()
                .filter(|i| i.get("type").and_then(Value::as_str) == Some("message"))
                .collect()
        })
        .unwrap_or_default()
}

/// One `Tokens` per API call when the response spans two or more `message` iterations that each
/// carry all four counts and a TTL split; otherwise empty.
fn message_calls(u: &Value) -> Vec<Tokens> {
    const COUNTS: [&str; 4] = [
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ];
    let msgs = message_iterations(u);
    if msgs.len() < 2 {
        return Vec::new();
    }
    msgs.iter()
        .map(|i| {
            let full = COUNTS
                .iter()
                .all(|k| i.get(k).and_then(Value::as_u64).is_some());
            let split = split(i).filter(|_| full)?;
            Some(tokens(i, Some(split)))
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// The cache TTL split of a usage object: summed over `message` iterations when each has one.
fn usage_split(u: &Value) -> Option<(u64, u64)> {
    let msgs = message_iterations(u);
    if !msgs.is_empty() {
        let parts: Option<Vec<(u64, u64)>> = msgs.iter().map(|i| split(i)).collect();
        if let Some(parts) = parts {
            return Some(parts.iter().fold((0, 0), |a, p| (a.0 + p.0, a.1 + p.1)));
        }
    }
    split(u)
}

fn tokens(u: &Value, split: Option<(u64, u64)>) -> Tokens {
    let (w5, w1) = split.unwrap_or((count(u, "cache_creation_input_tokens"), 0));
    Tokens {
        input: count(u, "input_tokens"),
        output: count(u, "output_tokens"),
        cache_read: count(u, "cache_read_input_tokens"),
        cache_write_5m: w5,
        cache_write_1h: w1,
    }
}

fn usage_has_null(u: &Value) -> bool {
    [
        "speed",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .iter()
    .any(|k| is_null(u, k))
}

// ----------------------------------------------------------------------------- candidates

struct Advisor {
    model: String,
    speed: Speed,
    tokens: Tokens,
}

struct Candidate {
    timestamp: jiff::Timestamp,
    model: String,
    speed: Speed,
    tokens: Tokens,
    /// Per-call counts when the response spans several calls; empty means one call (`tokens`).
    calls: Vec<Tokens>,
    advisors: Vec<Advisor>,
    sidechain: bool,
    message_id: Option<String>,
    request_id: Option<String>,
    session: String,
    has_split: bool,
    has_cost: bool,
}

impl Candidate {
    /// Larger is preferred when duplicates collapse.
    fn rank(&self) -> (bool, u64, Speed, bool, bool) {
        (
            !self.sidechain,
            self.tokens.total(),
            self.speed,
            self.has_split,
            self.has_cost,
        )
    }
}

fn read_file(path: &Path, path_session: &str, out: &mut Vec<Candidate>, stats: &mut ScanStats) {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(error) => {
            warn!(path = %path.display(), %error, "skipping unreadable transcript");
            stats.unreadable += 1;
            return;
        }
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                warn!(path = %path.display(), %error, "transcript read stopped early");
                stats.unreadable += 1;
                break;
            }
        }
        stats.lines += 1;
        if memchr::memmem::find(&buf, br#""usage""#).is_none() {
            continue;
        }
        let env: Envelope = match serde_json::from_slice(&buf) {
            Ok(e) => e,
            Err(_) => {
                stats.unparsable += 1;
                continue;
            }
        };
        let inner = progress_envelope(&env);
        for (e, fallback_ts) in [
            (Some(&env), None),
            (inner.as_ref(), env.timestamp.as_deref()),
        ] {
            if let Some(e) = e
                && let Some(c) = candidate(e, fallback_ts, path_session, stats)
            {
                out.push(c);
            }
        }
    }
}

/// `data.message` of an AgentProgress line, when it wraps an assistant message with usage.
fn progress_envelope(env: &Envelope) -> Option<Envelope> {
    let inner = env.data.as_ref()?.get("message")?;
    inner.get("message")?.get("usage")?;
    let mut e: Envelope = serde_json::from_value(inner.clone()).ok()?;
    if e.session_id.is_none() {
        e.session_id = env.session_id.clone();
    }
    if e.request_id.is_none() {
        e.request_id = env.request_id.clone();
    }
    if e.is_sidechain.is_none() {
        e.is_sidechain = env.is_sidechain;
    }
    Some(e)
}

fn candidate(
    env: &Envelope,
    fallback_ts: Option<&str>,
    path_session: &str,
    stats: &mut ScanStats,
) -> Option<Candidate> {
    let msg = env.message.as_ref()?;
    let usage = msg.usage.as_ref().filter(|u| u.is_object())?;
    let explicit_null = matches!(env.session_id, Some(None))
        || matches!(env.request_id, Some(None))
        || matches!(env.version, Some(None))
        || matches!(env.cost_usd, Some(None))
        || matches!(env.is_api_error, Some(None))
        || matches!(msg.id, Some(None))
        || matches!(msg.model, Some(None))
        || usage_has_null(usage);
    if explicit_null {
        stats.rejected_null += 1;
        return None;
    }
    let timestamp: jiff::Timestamp = env.timestamp.as_deref().or(fallback_ts)?.parse().ok()?;
    let split = usage_split(usage);
    let mut advisors = Vec::new();
    for it in usage
        .get("iterations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if it.get("type").and_then(Value::as_str) != Some("advisor_message") {
            continue;
        }
        let Some(model) = it
            .get("model")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
        else {
            continue;
        };
        if usage_has_null(it) {
            continue;
        }
        advisors.push(Advisor {
            model: model.to_owned(),
            speed: Speed::parse(it.get("speed").and_then(Value::as_str)),
            tokens: tokens(it, self::split(it)),
        });
    }
    Some(Candidate {
        timestamp,
        model: msg
            .model
            .clone()
            .flatten()
            .unwrap_or_else(|| "unknown".into()),
        speed: Speed::parse(usage.get("speed").and_then(Value::as_str)),
        tokens: tokens(usage, split),
        calls: message_calls(usage),
        advisors,
        sidechain: env.is_sidechain.unwrap_or(false),
        message_id: msg.id.clone().flatten(),
        request_id: env.request_id.clone().flatten(),
        session: env
            .session_id
            .clone()
            .flatten()
            .unwrap_or_else(|| path_session.to_owned()),
        has_split: split.is_some(),
        has_cost: matches!(env.cost_usd, Some(Some(_))),
    })
}

// ----------------------------------------------------------------------------- dedupe

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Request(String, String),
    NoRequest(String, String, u64, u64, u64),
    Unique(usize),
}

fn dedupe(cands: Vec<Candidate>, stats: &mut ScanStats) -> Vec<Record> {
    let main_copies: HashSet<(String, String)> = cands
        .iter()
        .filter(|c| !c.sidechain)
        .filter_map(|c| Some((c.session.clone(), c.message_id.clone()?)))
        .collect();
    let mut order: Vec<Key> = Vec::new();
    let mut best: HashMap<Key, Candidate> = HashMap::new();
    for (i, c) in cands.into_iter().enumerate() {
        if c.sidechain
            && let Some(id) = &c.message_id
            && main_copies.contains(&(c.session.clone(), id.clone()))
        {
            stats.sidechain_replays += 1;
            continue;
        }
        let key = match (&c.message_id, &c.request_id) {
            (Some(m), Some(r)) => Key::Request(m.clone(), r.clone()),
            (Some(m), None) => Key::NoRequest(
                m.clone(),
                c.session.clone(),
                c.tokens.input,
                c.tokens.cache_read,
                c.tokens.cache_write(),
            ),
            (None, _) => Key::Unique(i),
        };
        match best.get(&key) {
            Some(b) => {
                stats.duplicates += 1;
                if c.rank() > b.rank() {
                    best.insert(key, c);
                }
            }
            None => {
                order.push(key.clone());
                best.insert(key, c);
            }
        }
    }
    let mut out = Vec::new();
    for key in order {
        let Some(c) = best.remove(&key) else { continue };
        stats.advisor_calls += c.advisors.len();
        let calls = if c.calls.is_empty() {
            vec![c.tokens]
        } else {
            c.calls
        };
        let main = calls.into_iter().map(|t| (c.model.clone(), c.speed, t));
        for (model, speed, tokens) in c
            .advisors
            .into_iter()
            .map(|a| (a.model, a.speed, a.tokens))
            .chain(main)
        {
            if tokens.total() == 0 {
                stats.empty += 1;
                continue;
            }
            out.push(Record {
                source: Source::ClaudeCode,
                timestamp: c.timestamp,
                model,
                speed,
                tokens,
            });
        }
    }
    out
}
