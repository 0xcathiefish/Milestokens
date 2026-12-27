//! Usage history that outlives the logs: one JSON Lines file per device, one UTC day per line.
//!
//! Rules:
//! * A line holds the date, the short sha256 of the price table that priced the day, and
//!   source -> model -> token counts, requests and USD. The USD is stored because long-context
//!   tiers are judged per request and logs are pruned after about 30 days, so a day's value
//!   cannot be recomputed from its totals later.
//! * Merging a fresh scan, per day and within it per source (each tool prunes its logs on its
//!   own schedule):
//!   - a day the scan lacks keeps its line, and a source the scan lacks keeps its entries;
//!   - a source with the same counts keeps its entries, value included, unless the scan prices
//!     an entry the line left unpriced;
//!   - a source with fewer tokens than stored keeps its entries: its logs were partly pruned;
//!   - a source with more tokens, or new to the day, takes the scan's entries, priced with the
//!     current table.
//!
//!   A day where no source took the scan's entries keeps its line byte for byte, price hash
//!   included; otherwise the line's price hash becomes the current table's.
//! * Unchanged content is not written. A local write goes to a temporary file, then a rename.
//! * A file that does not parse is an error and is never overwritten.
//! * Each device writes only its own file; the cards sum every device's file.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::structs::{Bucket, Daily, Tokens};

const EXT: &str = "jsonl";
/// Hex digits of the price table's sha256 kept on each line.
const PRICE_ID_LEN: usize = 12;

#[derive(Debug, thiserror::Error)]
pub enum LedgerError {
    #[error("device name {0:?} must be 1-64 letters, digits, '-' or '_'")]
    Device(String),
    #[error("cannot read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} line {line} is not a usage day; fix or move the file, it is never overwritten")]
    Corrupt {
        path: PathBuf,
        line: usize,
        #[source]
        source: serde_json::Error,
    },
    #[error("{path} has {date} on two lines; fix or move the file, it is never overwritten")]
    Duplicate { path: PathBuf, date: Date },
    #[error("cannot serialise a usage day")]
    Json(#[from] serde_json::Error),
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// One line: a UTC day of one device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day {
    pub date: Date,
    /// Leading hex digits of the sha256 of the price table that last priced an entry of this day.
    pub prices: String,
    /// source -> model -> totals.
    pub usage: BTreeMap<String, BTreeMap<String, Bucket>>,
}

impl Day {
    fn buckets(&self) -> impl Iterator<Item = (&str, &str, &Bucket)> {
        self.usage
            .iter()
            .flat_map(|(s, models)| models.iter().map(move |(m, b)| (s.as_str(), m.as_str(), b)))
    }
}

/// One source's entries of a day: model -> totals.
type Models = BTreeMap<String, Bucket>;

fn total(models: &Models) -> u64 {
    models.values().map(|b| b.tokens.total()).sum()
}

fn unpriced(models: &Models) -> usize {
    models.values().filter(|b| b.usd.is_none()).count()
}

/// Counts per model, without the value.
fn counts(models: &Models) -> BTreeMap<&str, (Tokens, u64)> {
    models
        .iter()
        .map(|(m, b)| (m.as_str(), (b.tokens, b.requests)))
        .collect()
}

/// What `Ledger::merge` did with each day of the scan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Merge {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    /// The scan had fewer tokens than the line: the logs were pruned.
    pub kept: usize,
}

/// One device's history file.
#[derive(Debug, Clone)]
pub struct Ledger {
    path: PathBuf,
    days: BTreeMap<Date, Day>,
    /// The bytes it was read from, to skip writing unchanged content.
    read: Vec<u8>,
}

impl Ledger {
    /// `<device>.jsonl`, the file name of a device's ledger.
    pub fn file_name(device: &str) -> Result<String, LedgerError> {
        let ok = (1..=64).contains(&device.len())
            && device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            return Err(LedgerError::Device(device.to_owned()));
        }
        Ok(format!("{device}.{EXT}"))
    }

    /// `<dir>/<device>.jsonl`.
    pub fn path_for(dir: &Path, device: &str) -> Result<PathBuf, LedgerError> {
        Ok(dir.join(Self::file_name(device)?))
    }

    /// Reads a local file; a missing file is an empty history.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, LedgerError> {
        let path = path.into();
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(LedgerError::Read { path, source }),
        };
        Self::parse(path, bytes)
    }

    /// Parses a ledger's bytes; empty bytes are an empty history. `path` names it in errors.
    fn parse(path: PathBuf, bytes: Vec<u8>) -> Result<Self, LedgerError> {
        let mut days = BTreeMap::new();
        for (i, line) in bytes.split(|&b| b == b'\n').enumerate() {
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let day: Day = match serde_json::from_slice(line) {
                Ok(d) => d,
                Err(source) => {
                    return Err(LedgerError::Corrupt {
                        path,
                        line: i + 1,
                        source,
                    });
                }
            };
            if let Some(dup) = days.insert(day.date, day) {
                return Err(LedgerError::Duplicate {
                    path,
                    date: dup.date,
                });
            }
        }
        Ok(Self {
            path,
            days,
            read: bytes,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn days(&self) -> impl Iterator<Item = &Day> {
        self.days.values()
    }

    /// Folds a priced scan into the history; `prices_sha256` names the table that priced it.
    pub fn merge(&mut self, fresh: &Daily, prices_sha256: &str) -> Merge {
        let mut m = Merge::default();
        let prices: String = prices_sha256.chars().take(PRICE_ID_LEN).collect();
        for (date, usage) in fresh {
            let Ok(date) = date.parse::<Date>() else {
                continue;
            };
            let mut usage = usage.clone();
            for b in usage.values_mut().flat_map(|models| models.values_mut()) {
                b.usd = b.usd.map(|v| (v * 1e6).round() / 1e6);
            }
            let Some(old) = self.days.get(&date) else {
                m.added += 1;
                let prices = prices.clone();
                self.days.insert(
                    date,
                    Day {
                        date,
                        prices,
                        usage,
                    },
                );
                continue;
            };
            let mut merged = old.usage.clone();
            let (mut changed, mut kept) = (false, false);
            for (source, models) in usage {
                match old.usage.get(&source) {
                    Some(stored) if counts(stored) == counts(&models) => {
                        if unpriced(&models) >= unpriced(stored) {
                            continue;
                        }
                    }
                    Some(stored) if total(&models) < total(stored) => {
                        kept = true;
                        continue;
                    }
                    _ => {}
                }
                merged.insert(source, models);
                changed = true;
            }
            if changed {
                m.updated += 1;
                let prices = prices.clone();
                self.days.insert(
                    date,
                    Day {
                        date,
                        prices,
                        usage: merged,
                    },
                );
            } else if kept {
                m.kept += 1;
            } else {
                m.unchanged += 1;
            }
        }
        m
    }

    /// The file content for the current days, and whether it differs from what was read.
    fn content(&self) -> Result<(String, bool), LedgerError> {
        let mut text = String::new();
        for day in self.days.values() {
            text.push_str(&serde_json::to_string(day)?);
            text.push('\n');
        }
        let changed = text.as_bytes() != self.read;
        Ok((text, changed))
    }

    /// Writes the local file unless it already holds this content; returns whether it wrote.
    pub fn save(&mut self) -> Result<bool, LedgerError> {
        let (text, changed) = self.content()?;
        if !changed {
            return Ok(false);
        }
        let err = |source| LedgerError::Write {
            path: self.path.clone(),
            source,
        };
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = self
            .path
            .with_extension(format!("{EXT}.{}.tmp", std::process::id()));
        fs::write(&tmp, &text).map_err(err)?;
        fs::rename(&tmp, &self.path).map_err(err)?;
        self.read = text.into_bytes();
        Ok(true)
    }
}

/// Every device's ledger in a data directory.
#[derive(Debug, Clone, Default)]
pub struct Ledgers {
    ledgers: Vec<Ledger>,
}

/// All-time sums over every device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub tokens: Tokens,
    pub requests: u64,
    /// Value of the priced entries.
    pub usd: f64,
    pub unpriced_tokens: u64,
    pub unpriced_models: BTreeSet<String>,
}

impl Ledgers {
    /// Opens every `*.jsonl` file in `dir`, in name order; a missing directory has none.
    pub fn load(dir: &Path) -> Result<Self, LedgerError> {
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => {
                return Err(LedgerError::Read {
                    path: dir.to_owned(),
                    source,
                });
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|x| x == EXT) && p.is_file())
            .collect();
        paths.sort();
        let ledgers = paths
            .into_iter()
            .map(Ledger::open)
            .collect::<Result<_, _>>()?;
        Ok(Self { ledgers })
    }

    pub fn len(&self) -> usize {
        self.ledgers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ledgers.is_empty()
    }

    /// Every device's days summed per date, source and model.
    pub fn daily(&self) -> Daily {
        let mut out = Daily::new();
        for day in self.ledgers.iter().flat_map(Ledger::days) {
            for (source, model, b) in day.buckets() {
                let slot = out
                    .entry(day.date.to_string())
                    .or_default()
                    .entry(source.to_owned())
                    .or_default()
                    .entry(model.to_owned());
                match slot {
                    Entry::Vacant(v) => {
                        v.insert(*b);
                    }
                    Entry::Occupied(mut o) => o.get_mut().add(b),
                }
            }
        }
        out
    }

    pub fn totals(&self) -> Totals {
        let mut t = Totals::default();
        for day in self.ledgers.iter().flat_map(Ledger::days) {
            for (_, model, b) in day.buckets() {
                t.tokens.add(&b.tokens);
                t.requests += b.requests;
                match b.usd {
                    Some(usd) => t.usd += usd,
                    None => {
                        t.unpriced_tokens += b.tokens.total();
                        t.unpriced_models.insert(model.to_owned());
                    }
                }
            }
        }
        t
    }
}
