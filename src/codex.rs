//! Codex rollouts: `<home>/sessions/**` and `<home>/archived_sessions/**`, as `*.jsonl` or
//! Zstandard-compressed `*.jsonl.zst`, where the homes are the comma-separated paths in
//! `CODEX_HOME`, or else `~/.codex`.
//!
//! The rules follow the Codex adapter of ccusage (MIT, <https://github.com/ccusage/ccusage>,
//! `rust/adapters/codex`):
//!
//! * Within one home, a rollout in `sessions/` wins over the one at the same relative path in
//!   `archived_sessions/`, and in one directory a plain file wins over its `.zst` copy.
//! * Usage comes from `event_msg` lines of type `token_count`. `total_token_usage` is cumulative
//!   and `last_token_usage` is the request. The request is `last_token_usage` only when the
//!   cumulative total moved since the previous snapshot, else the difference of the totals, so a
//!   repeated snapshot counts nothing. A snapshot without a usable timestamp still moves the
//!   baseline but is not counted.
//! * Codex also writes a `token_usage_record` per request, which its `token_count` already
//!   covers. A record counts on its own only for automatic compaction: its `response_id` matches a
//!   `compacted` line's `compaction_response_id` (in either order) and no advancing `token_count`
//!   after it accounts for it (the same usage, or a total equal to its `thread_token_usage`).
//!   Compactions collapse on response id across files.
//! * The model is the line's own, else the latest `turn_context`'s, else `gpt-5`.
//!   `codex-auto-review` hides its model, so it resolves by date along ccusage's routing timeline.
//! * `input_tokens` includes the cached and cache-write tokens and `output_tokens` includes
//!   reasoning. A request is therefore input minus cached minus cache writes as input, cached as
//!   cache reads, cache writes as five-minute writes, and output. Service tiers are not read.
//! * A fork (`session_meta.payload.forked_from_id`, or a spawned subagent's `parent_thread_id`)
//!   starts with a copy of its parent's history under new timestamps. Its usage before the first
//!   line naming its own thread (for a spawned subagent, also a usage record naming no thread)
//!   loses the longest leading run that equals the start of the parent's usage up to the fork, or
//!   its end. Usage after a line naming another thread and before the child's own first line is
//!   a copy even when the parent log is gone. A fork with a `history_base` copies nothing.
//! * Identical requests in different files (timestamp, model, counts, and ordinal among
//!   identical requests of their own file) count once, so archived and other verbatim copies are
//!   not counted twice. This replaces ccusage's fork-depth settlement of matched requests.
//! * Saved `codex exec --json` event streams are not read.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::{debug, warn};

use crate::claude::home_dir;
use crate::structs::{Record, Source, Speed, Tokens};

#[derive(Debug, thiserror::Error)]
pub enum CodexError {
    #[error("cannot read Codex sessions in {path}")]
    ReadRoot {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// What a scan saw.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CodexStats {
    pub files: usize,
    pub lines: usize,
    pub unreadable: usize,
    pub unparsable: usize,
    pub invalid_usage: usize,
    pub no_timestamp: usize,
    pub compactions: usize,
    /// Requests of a fork's copied history, skipped.
    pub replayed: usize,
    /// Forks whose parent log was not found.
    pub missing_parents: usize,
    pub duplicates: usize,
}

#[derive(Debug, Default)]
pub struct CodexScan {
    pub records: Vec<Record>,
    pub stats: CodexStats,
}

/// Reader of the Codex rollouts under a set of Codex homes.
#[derive(Debug, Clone)]
pub struct Codex {
    homes: Vec<PathBuf>,
}

const DIRS: [&str; 2] = ["sessions", "archived_sessions"];
const FALLBACK_MODEL: &str = "gpt-5";
const AUTO_REVIEW: &str = "codex-auto-review";
/// Where ccusage estimates `codex-auto-review` was routed from each date on.
const AUTO_REVIEW_ROUTES: [((i16, i8, i8), &str); 7] = [
    ((2026, 7, 30), "gpt-5.6-luna"),
    ((2026, 3, 5), "gpt-5.4"),
    ((2026, 2, 5), "gpt-5.3-codex"),
    ((2025, 12, 11), "gpt-5.2-codex"),
    ((2025, 11, 13), "gpt-5.1-codex"),
    ((2025, 9, 15), "gpt-5-codex"),
    ((2025, 8, 7), FALLBACK_MODEL),
];

impl Codex {
    pub fn new(homes: Vec<PathBuf>) -> Self {
        Self { homes }
    }

    /// The homes in `CODEX_HOME`, or `~/.codex`.
    pub fn discover() -> Self {
        let homes = match std::env::var("CODEX_HOME") {
            Ok(v) if !v.trim().is_empty() => v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect(),
            _ => home_dir()
                .map(|h| vec![h.join(".codex")])
                .unwrap_or_default(),
        };
        Self::new(homes)
    }

    /// The `sessions` and `archived_sessions` directories that exist.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.homes
            .iter()
            .flat_map(|h| DIRS.map(|d| h.join(d)))
            .filter(|p| p.is_dir())
            .collect()
    }

    /// Reads every rollout and returns the deduplicated usage records.
    pub fn load(&self) -> Result<CodexScan, CodexError> {
        let mut stats = CodexStats::default();
        let mut rollouts = Vec::new();
        for file in self.files(&mut stats)? {
            stats.files += 1;
            if let Some(r) = read_rollout(&file, &mut stats) {
                rollouts.push(r);
            }
        }
        let kept = resolve_forks(&rollouts, &mut stats);
        let records = dedupe(&rollouts, &kept, &mut stats);
        debug!(?stats, "codex scan");
        Ok(CodexScan { records, stats })
    }

    /// Rollout files in read order: per home, `sessions` before `archived_sessions`, by path.
    fn files(&self, stats: &mut CodexStats) -> Result<Vec<PathBuf>, CodexError> {
        // (home, relative path without .zst) -> (directory rank, compressed, file)
        let mut chosen: HashMap<(usize, PathBuf), (usize, bool, PathBuf)> = HashMap::new();
        for (h, home) in self.homes.iter().enumerate() {
            for (rank, dir) in DIRS.iter().enumerate() {
                let root = home.join(dir);
                if !root.is_dir() {
                    continue;
                }
                fs::read_dir(&root).map_err(|source| CodexError::ReadRoot {
                    path: root.clone(),
                    source,
                })?;
                let mut found = Vec::new();
                walk(&root, &mut found, stats);
                for file in found {
                    let rel = file.strip_prefix(&root).unwrap_or(&file);
                    let name = rel.to_string_lossy();
                    let compressed = name.ends_with(".zst");
                    let key = PathBuf::from(name.trim_end_matches(".zst"));
                    let entry = (rank, compressed, file.clone());
                    match chosen.get(&(h, key.clone())) {
                        Some((r, c, _)) if *r < rank || (*r == rank && !*c) => {}
                        _ => {
                            chosen.insert((h, key), entry);
                        }
                    }
                }
            }
        }
        let mut files: Vec<((usize, usize, PathBuf), PathBuf)> = chosen
            .into_iter()
            .map(|((h, key), (rank, _, file))| ((h, rank, key), file))
            .collect();
        files.sort();
        Ok(files.into_iter().map(|(_, f)| f).collect())
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, stats: &mut CodexStats) {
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
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            walk(&path, out, stats);
        } else if kind.is_file() && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")) {
            out.push(path);
        }
    }
}

// ----------------------------------------------------------------------------- usage

/// Codex token counts, clamped so that cached plus cache-write never exceed input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Usage {
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
    reasoning: u64,
    total: u64,
}

/// A usage field: absent, present but not usage, or usage.
enum Field {
    Missing,
    Malformed,
    Found(Usage),
}

impl Field {
    fn of(v: Option<&Value>) -> Field {
        let Some(v) = v.filter(|v| !v.is_null()) else {
            return Field::Missing;
        };
        Usage::parse(v).map_or(Field::Malformed, Field::Found)
    }

    fn found(&self) -> Option<Usage> {
        match self {
            Field::Found(u) => Some(*u),
            _ => None,
        }
    }

    fn malformed(&self) -> bool {
        matches!(self, Field::Malformed)
    }
}

impl Usage {
    /// An object of counts; `None` when it is not one or a count is not a whole number.
    fn parse(v: &Value) -> Option<Usage> {
        let obj = v.as_object()?;
        let mut bad = false;
        let mut first = |keys: &[&str]| -> Option<u64> {
            let v = keys
                .iter()
                .find_map(|k| obj.get(*k).filter(|v| !v.is_null()))?;
            let n = v.as_u64();
            bad |= n.is_none();
            n
        };
        let input = first(&["input_tokens", "prompt_tokens", "input"]).unwrap_or(0);
        let output = first(&["output_tokens", "completion_tokens", "output"]).unwrap_or(0);
        let reasoning = first(&["reasoning_output_tokens", "reasoning_tokens"]).unwrap_or(0);
        let cached = first(&[
            "cached_input_tokens",
            "cache_read_input_tokens",
            "cached_tokens",
        ])
        .unwrap_or(0);
        let cache_write =
            first(&["cache_write_input_tokens", "cache_creation_input_tokens"]).unwrap_or(0);
        let total = first(&["total_tokens"])
            .filter(|t| *t > 0)
            .unwrap_or(input.saturating_add(output));
        if bad {
            return None;
        }
        Some(
            Usage {
                input,
                cached,
                cache_write,
                output,
                reasoning,
                total,
            }
            .clamped(),
        )
    }

    fn clamped(mut self) -> Usage {
        self.cached = self.cached.min(self.input);
        self.cache_write = self.cache_write.min(self.input - self.cached);
        self
    }

    fn minus(&self, prev: Option<&Usage>) -> Usage {
        let p = prev.copied().unwrap_or_default();
        Usage {
            input: self.input.saturating_sub(p.input),
            cached: self.cached.saturating_sub(p.cached),
            cache_write: self.cache_write.saturating_sub(p.cache_write),
            output: self.output.saturating_sub(p.output),
            reasoning: self.reasoning.saturating_sub(p.reasoning),
            total: self.total.saturating_sub(p.total),
        }
        .clamped()
    }

    fn is_empty(&self) -> bool {
        self.input == 0
            && self.cached == 0
            && self.cache_write == 0
            && self.output == 0
            && self.reasoning == 0
    }

    fn tokens(&self) -> Tokens {
        Tokens {
            input: self.input - self.cached - self.cache_write,
            output: self.output,
            cache_read: self.cached,
            cache_write_5m: self.cache_write,
            cache_write_1h: 0,
        }
    }
}

// ----------------------------------------------------------------------------- one rollout

#[derive(Debug, Default)]
struct Meta {
    id: Option<String>,
    /// The parent whose history this rollout starts with a copy of.
    parent: Option<String>,
    spawned: bool,
    at: Option<jiff::Timestamp>,
}

#[derive(Debug, Clone)]
struct Event {
    timestamp: jiff::Timestamp,
    model: String,
    usage: Usage,
    /// Set for compaction usage, which collapses on it; requests from `token_count` have none.
    response_id: Option<String>,
}

#[derive(Debug)]
struct Rollout {
    meta: Meta,
    events: Vec<Event>,
    /// Index of the first event after the first line naming this rollout's own thread.
    own_start: Option<usize>,
    /// Index of the first event after the first line naming another thread.
    foreign_start: Option<usize>,
    /// Where a spawned subagent's copied history ended, at a usage record naming no thread.
    closed_at: Option<usize>,
}

#[derive(Default)]
struct State {
    previous_total: Option<Usage>,
    model: Option<String>,
    compacted: HashSet<String>,
    /// Usage records not yet covered by a snapshot nor matched by a compaction.
    pending: HashMap<String, (Event, Option<Usage>)>,
    emitted: HashSet<String>,
    latest_record: Option<String>,
}

fn open(path: &Path) -> std::io::Result<Box<dyn Read>> {
    let file = fs::File::open(path)?;
    if path.extension().is_some_and(|e| e == "zst") {
        Ok(Box::new(Frames::new(BufReader::new(file))?))
    } else {
        Ok(Box::new(file))
    }
}

type Decoder =
    ruzstd::decoding::StreamingDecoder<BufReader<fs::File>, ruzstd::decoding::FrameDecoder>;

/// A Zstandard stream of one or more frames: ruzstd's decoder stops after the first.
struct Frames(Option<Decoder>);

impl Frames {
    fn new(reader: BufReader<fs::File>) -> std::io::Result<Self> {
        Ok(Self(Some(frame(reader)?)))
    }
}

fn frame(reader: BufReader<fs::File>) -> std::io::Result<Decoder> {
    ruzstd::decoding::StreamingDecoder::new(reader)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
}

impl Read for Frames {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while let Some(dec) = self.0.as_mut() {
            let n = dec.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let mut reader = self.0.take().map(Decoder::into_inner).expect("decoder");
            if !reader.fill_buf()?.is_empty() {
                self.0 = Some(frame(reader)?);
            }
        }
        Ok(0)
    }
}

/// Lines that can matter: everything else is skipped before parsing.
const MARKERS: [&[u8]; 5] = [
    b"token_count",
    b"turn_context",
    b"token_usage_record",
    b"compacted",
    b"thread_settings_applied",
];

fn read_rollout(path: &Path, stats: &mut CodexStats) -> Option<Rollout> {
    let reader = match open(path) {
        Ok(r) => r,
        Err(error) => {
            warn!(path = %path.display(), %error, "skipping unreadable rollout");
            stats.unreadable += 1;
            return None;
        }
    };
    let mut reader = BufReader::new(reader);
    let mut r = Rollout {
        meta: Meta::default(),
        events: Vec::new(),
        own_start: None,
        foreign_start: None,
        closed_at: None,
    };
    let mut state = State::default();
    let mut buf = Vec::new();
    let mut first = true;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                warn!(path = %path.display(), %error, "rollout read stopped early");
                stats.unreadable += 1;
                break;
            }
        }
        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        stats.lines += 1;
        if std::mem::take(&mut first)
            && let Some(meta) = session_meta(path, &buf)
        {
            r.meta = meta;
            continue;
        }
        if !MARKERS
            .iter()
            .any(|m| memchr::memmem::find(&buf, m).is_some())
        {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
            stats.unparsable += 1;
            continue;
        };
        observe_marker(&mut r, &v);
        entry(&v, &mut state, &mut r.events, stats);
    }
    Some(r)
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn timestamp(v: &Value) -> Option<jiff::Timestamp> {
    text(v, "timestamp")?.parse().ok()
}

/// The first line's `session_meta`, when it is one.
fn session_meta(path: &Path, line: &[u8]) -> Option<Meta> {
    let v: Value = serde_json::from_slice(line).ok()?;
    if text(&v, "type") != Some("session_meta") {
        return None;
    }
    let p = v.get("payload").filter(|p| p.is_object());
    let id = p.and_then(|p| text(p, "id")).map(str::to_owned);
    let spawn_parent = p
        .and_then(|p| p.pointer("/source/subagent/thread_spawn"))
        .and_then(|s| text(s, "parent_thread_id"));
    let lineage = p.and_then(|p| text(p, "forked_from_id")).or(spawn_parent);
    let history_base = p
        .and_then(|p| p.get("history_base"))
        .is_some_and(|h| !h.is_null());
    // A later rollout file of a thread (`rollout-<time>-<thread>_<rollout>`) is not a fork.
    let continuation = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(rollout_identity)
        .is_some_and(|(thread, rollout)| thread != rollout && id.as_deref() == Some(thread));
    Some(Meta {
        parent: lineage
            .filter(|_| !history_base && !continuation)
            .map(str::to_owned),
        spawned: spawn_parent.is_some(),
        at: timestamp(&v),
        id,
    })
}

/// (thread, rollout) ids of `rollout-YYYY-MM-DDTHH-MM-SS-<thread>[_<rollout>].jsonl[.zst]`.
fn rollout_identity(name: &str) -> Option<(&str, &str)> {
    let name = name.trim_end_matches(".zst").trim_end_matches(".jsonl");
    let rest = name.strip_prefix("rollout-")?;
    let (time, ids) = rest.split_at_checked(20)?;
    let time_ok = time.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 | 13 | 16 | 19 => b == b'-',
        10 => b == b'T',
        _ => b.is_ascii_digit(),
    });
    if !time_ok {
        return None;
    }
    let (thread, rollout) = ids.split_once('_').unwrap_or((ids, ids));
    (is_uuid(thread) && is_uuid(rollout)).then_some((thread, rollout))
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Tracks which thread a fork's lines belong to, until its copied history is closed.
fn observe_marker(r: &mut Rollout, v: &Value) {
    if r.meta.parent.is_none() || r.closed_at.is_some() {
        return;
    }
    let payload = v.get("payload");
    let record = text(v, "type") == Some("token_usage_record");
    let settings = text(v, "type") == Some("event_msg")
        && payload.and_then(|p| text(p, "type")) == Some("thread_settings_applied");
    if !record && !settings {
        return;
    }
    let thread = payload.and_then(|p| text(p, "thread_id"));
    let own = r.meta.id.as_deref();
    let at = r.events.len();
    if thread.is_some() && thread == own {
        r.own_start.get_or_insert(at);
        if record {
            r.closed_at = Some(at);
        }
    } else if record && thread.is_none() && r.meta.spawned {
        r.closed_at = Some(at);
    } else if thread.is_some() && own.is_some() && r.own_start.is_none() {
        r.foreign_start.get_or_insert(at);
    }
}

/// The model named on a payload: `model`, `model_name` or `metadata.model`.
fn named_model(v: Option<&Value>) -> Option<String> {
    let v = v?;
    text(v, "model")
        .or_else(|| text(v, "model_name"))
        .or_else(|| v.get("metadata").and_then(|m| text(m, "model")))
        .map(str::to_owned)
}

/// The model to bill: `parsed` becomes the current one; `codex-auto-review` follows its routes.
fn resolve_model(
    parsed: Option<String>,
    at: jiff::Timestamp,
    current: &mut Option<String>,
) -> String {
    if parsed.is_some() {
        *current = parsed;
    }
    let model = current.get_or_insert_with(|| FALLBACK_MODEL.to_owned());
    if model != AUTO_REVIEW {
        return model.clone();
    }
    let date = jiff::tz::TimeZone::UTC.to_datetime(at).date();
    AUTO_REVIEW_ROUTES
        .iter()
        .find(|((y, m, d), _)| jiff::civil::date(*y, *m, *d) <= date)
        .map_or(FALLBACK_MODEL, |(_, model)| model)
        .to_owned()
}

fn entry(v: &Value, s: &mut State, out: &mut Vec<Event>, stats: &mut CodexStats) {
    let payload = v.get("payload");
    match text(v, "type") {
        Some("turn_context") => {
            if let Some(m) = named_model(payload) {
                s.model = Some(m);
            }
        }
        Some("compacted") => {
            let Some(id) = payload.and_then(|p| text(p, "compaction_response_id")) else {
                return;
            };
            s.compacted.insert(id.to_owned());
            if let Some((event, _)) = s.pending.remove(id)
                && s.emitted.insert(id.to_owned())
            {
                stats.compactions += 1;
                out.push(event);
            }
        }
        Some("token_usage_record") => usage_record(payload, v, s, out, stats),
        Some("event_msg") if payload.and_then(|p| text(p, "type")) == Some("token_count") => {
            token_count(payload, v, s, out, stats)
        }
        _ => {}
    }
}

fn usage_record(
    payload: Option<&Value>,
    v: &Value,
    s: &mut State,
    out: &mut Vec<Event>,
    stats: &mut CodexStats,
) {
    let Some(p) = payload else { return };
    let Some(id) = text(p, "response_id").map(str::to_owned) else {
        return;
    };
    if s.emitted.contains(&id) {
        return;
    }
    let usage = match Field::of(p.get("usage")) {
        Field::Missing => return,
        Field::Malformed => {
            stats.invalid_usage += 1;
            return;
        }
        Field::Found(u) => u,
    };
    let thread = Field::of(p.get("thread_token_usage"));
    if thread.malformed() {
        stats.invalid_usage += 1;
        return;
    }
    let Some(at) = timestamp(v) else {
        stats.no_timestamp += 1;
        return;
    };
    if usage.is_empty() {
        return;
    }
    // The record's own model does not change the turn's.
    let mut model = s.model.clone();
    let event = Event {
        timestamp: at,
        model: resolve_model(named_model(Some(p)), at, &mut model),
        usage,
        response_id: Some(id.clone()),
    };
    s.latest_record = Some(id.clone());
    if s.compacted.contains(&id) {
        if s.emitted.insert(id) {
            stats.compactions += 1;
            out.push(event);
        }
    } else {
        s.pending.entry(id).or_insert((event, thread.found()));
    }
}

fn token_count(
    payload: Option<&Value>,
    v: &Value,
    s: &mut State,
    out: &mut Vec<Event>,
    stats: &mut CodexStats,
) {
    let info = payload
        .and_then(|p| p.get("info"))
        .filter(|i| i.is_object());
    let last = Field::of(info.and_then(|i| i.get("last_token_usage")));
    let total = Field::of(info.and_then(|i| i.get("total_token_usage")));
    let total_usage = total.found();
    let advanced = total_usage.is_none_or(|t| s.previous_total != Some(t));
    let delta = last
        .found()
        .filter(|_| advanced)
        .or_else(|| total_usage.map(|t| t.minus(s.previous_total.as_ref())));
    if total_usage.is_some() {
        s.previous_total = total_usage;
    }
    if last.malformed() || total.malformed() {
        stats.invalid_usage += 1;
        return;
    }
    let Some(at) = timestamp(v) else {
        if !matches!((&last, &total), (Field::Missing, Field::Missing)) {
            stats.no_timestamp += 1;
        }
        return;
    };
    let Some(usage) = delta.filter(|u| !u.is_empty()) else {
        return;
    };
    // A snapshot that accounts for the latest usage record means that request is this one.
    if advanced
        && let Some(id) = &s.latest_record
        && s.pending.get(id).is_some_and(|(e, thread)| {
            e.usage == usage || thread.zip(total_usage).is_some_and(|(a, b)| a == b)
        })
    {
        s.pending.remove(id);
        s.emitted.insert(id.clone());
    }
    let parsed = named_model(payload).or_else(|| named_model(info));
    out.push(Event {
        timestamp: at,
        model: resolve_model(parsed, at, &mut s.model),
        usage,
        response_id: None,
    });
}

// ----------------------------------------------------------------------------- across rollouts

/// Which events of each rollout are its own, after dropping a fork's copied history.
fn resolve_forks(rollouts: &[Rollout], stats: &mut CodexStats) -> Vec<Vec<bool>> {
    let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, r) in rollouts.iter().enumerate() {
        if let Some(id) = &r.meta.id {
            by_id.entry(id).or_default().push(i);
        }
    }
    let replayable = |e: &Event| e.response_id.is_none();
    rollouts
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut keep = vec![true; r.events.len()];
            let Some(parent_id) = &r.meta.parent else {
                return keep;
            };
            let parent = by_id
                .get(parent_id.as_str())
                .and_then(|ps| ps.iter().find(|&&j| j != i))
                .map(|&j| &rollouts[j]);
            // The parent's requests up to the fork.
            let stream: Vec<Usage> = parent
                .map(|p| {
                    p.events
                        .iter()
                        .filter(|e| replayable(e))
                        .take_while(|e| r.meta.at.is_none_or(|at| e.timestamp <= at))
                        .map(|e| e.usage)
                        .collect()
                })
                .unwrap_or_default();
            let window = r
                .own_start
                .or(r.closed_at)
                .unwrap_or(r.events.len())
                .min(r.events.len());
            let (unproven, copied) = match (r.foreign_start, r.own_start) {
                (Some(f), Some(o)) => (f, f..o),
                _ => (window, 0..0),
            };
            if parent.is_none() && r.events[..unproven].iter().any(replayable) {
                warn!(parent = %parent_id, "fork's parent rollout not found; its copied usage may count twice");
                stats.missing_parents += 1;
            }
            let leading: Vec<Usage> = r.events[..window]
                .iter()
                .filter(|e| replayable(e))
                .map(|e| e.usage)
                .take(stream.len())
                .collect();
            let mut inherited = replayed_len(&stream, &leading);
            for (k, e) in r.events.iter().enumerate() {
                if !replayable(e) {
                    continue;
                }
                if k < window && inherited > 0 {
                    inherited -= 1;
                    keep[k] = false;
                } else if copied.contains(&k) {
                    keep[k] = false;
                }
            }
            stats.replayed += keep.iter().filter(|k| !**k).count();
            keep
        })
        .collect()
}

/// The longest leading run of `child` equal to the start of `parent`, or to its end.
fn replayed_len(parent: &[Usage], child: &[Usage]) -> usize {
    let prefix = parent.iter().zip(child).take_while(|(p, c)| p == c).count();
    let tail = (1..=child.len().min(parent.len()))
        .rev()
        .find(|&n| parent[parent.len() - n..] == child[..n])
        .unwrap_or(0);
    prefix.max(tail)
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Compaction(String),
    Request(jiff::Timestamp, String, Usage, usize),
}

fn dedupe(rollouts: &[Rollout], kept: &[Vec<bool>], stats: &mut CodexStats) -> Vec<Record> {
    let mut seen: HashSet<Key> = HashSet::new();
    let mut out = Vec::new();
    for (r, keep) in rollouts.iter().zip(kept) {
        let mut ordinals: HashMap<(jiff::Timestamp, &str, Usage), usize> = HashMap::new();
        for (e, _) in r.events.iter().zip(keep).filter(|(_, k)| **k) {
            let key = match &e.response_id {
                Some(id) => Key::Compaction(id.clone()),
                None => {
                    let n = ordinals
                        .entry((e.timestamp, e.model.as_str(), e.usage))
                        .or_default();
                    *n += 1;
                    Key::Request(e.timestamp, e.model.clone(), e.usage, *n)
                }
            };
            if !seen.insert(key) {
                stats.duplicates += 1;
                continue;
            }
            let tokens = e.usage.tokens();
            if tokens.total() == 0 {
                continue;
            }
            out.push(Record {
                source: Source::Codex,
                timestamp: e.timestamp,
                model: e.model.clone(),
                speed: Speed::Unspecified,
                tokens,
            });
        }
    }
    out
}
