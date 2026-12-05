//! API list prices from LiteLLM's public table, and what a set of records would cost at them.
//!
//! Rules:
//! * The table is the whole JSON file at [`PRICES_URL`]; there is no per-model endpoint, so it is
//!   downloaded on every refresh and looked up locally.
//! * A download whose sha256 equals the cached table's is skipped: nothing is written. A new
//!   table replaces the cache only after it parses, by rename, so a truncated download or an
//!   error page never destroys a good cache. When the download fails, the cached table is used.
//! * Rows are read leniently: a row without a numeric input and output price is skipped.
//! * Missing cache rates fall back to Anthropic's list multipliers of the input price: 0.1x for
//!   reads, 1.25x for five-minute writes and 2x for one-hour writes.
//! * Long-context tiers (`*_above_<N>k_tokens`) price the whole request at the tier rate when its
//!   prompt (input + cache read + cache write) exceeds N thousand tokens. A tier field the row
//!   omits keeps the base rate.
//! * A model is matched by exact name, then by its name without a `-YYYYMMDD` date suffix.
//! * Fast mode is priced like standard mode.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::structs::{Record, Tokens};

pub const PRICES_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

const TABLE_FILE: &str = "prices.json";
const META_FILE: &str = "prices.meta.json";
/// The table is about 5 MiB; anything far larger is not it.
const MAX_DOWNLOAD: u64 = 64 << 20;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Base and tier field names, in `Rates` order.
const FIELDS: [&str; 5] = [
    "input_cost_per_token",
    "output_cost_per_token",
    "cache_read_input_token_cost",
    "cache_creation_input_token_cost",
    "cache_creation_input_token_cost_above_1hr",
];

#[derive(Debug, thiserror::Error)]
pub enum PricingError {
    #[error("price table is not a JSON object")]
    Json(#[from] serde_json::Error),
    #[error("price table has no priced models")]
    NoRows,
    #[error("cannot download {PRICES_URL}")]
    Fetch(#[source] Box<ureq::Error>),
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// USD per token.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write_5m: f64,
    cache_write_1h: f64,
}

impl Rates {
    fn with(mut self, field: usize, value: f64) -> Self {
        match field {
            0 => self.input = value,
            1 => self.output = value,
            2 => self.cache_read = value,
            3 => self.cache_write_5m = value,
            _ => self.cache_write_1h = value,
        }
        self
    }

    fn cost(&self, t: &Tokens) -> f64 {
        t.input as f64 * self.input
            + t.output as f64 * self.output
            + t.cache_read as f64 * self.cache_read
            + t.cache_write_5m as f64 * self.cache_write_5m
            + t.cache_write_1h as f64 * self.cache_write_1h
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ModelPrice {
    base: Rates,
    /// (prompt tokens the tier starts above, rates), ascending.
    tiers: Vec<(u64, Rates)>,
}

impl ModelPrice {
    fn from_row(row: &serde_json::Map<String, Value>) -> Option<Self> {
        let num = |k: &str| row.get(k).and_then(Value::as_f64);
        let input = num(FIELDS[0])?;
        let base = Rates {
            input,
            output: num(FIELDS[1])?,
            cache_read: num(FIELDS[2]).unwrap_or(input * 0.1),
            cache_write_5m: num(FIELDS[3]).unwrap_or(input * 1.25),
            cache_write_1h: num(FIELDS[4]).unwrap_or(input * 2.0),
        };
        let mut tiers: BTreeMap<u64, Rates> = BTreeMap::new();
        for (key, value) in row {
            let Some((field, above)) = key
                .strip_suffix("k_tokens")
                .and_then(|k| k.rsplit_once("_above_"))
            else {
                continue;
            };
            let (Some(field), Ok(above), Some(value)) = (
                FIELDS.iter().position(|f| *f == field),
                above.parse::<u64>(),
                value.as_f64(),
            ) else {
                continue;
            };
            let rates = tiers.entry(above * 1000).or_insert(base);
            *rates = rates.with(field, value);
        }
        Some(Self {
            base,
            tiers: tiers.into_iter().collect(),
        })
    }

    fn cost(&self, t: &Tokens) -> f64 {
        let prompt = t.input + t.cache_read + t.cache_write();
        let rates = self
            .tiers
            .iter()
            .rev()
            .find(|(above, _)| prompt > *above)
            .map_or(&self.base, |(_, r)| r);
        rates.cost(t)
    }
}

/// What a set of records costs at list prices, and what could not be priced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Valuation {
    pub usd: f64,
    pub priced: usize,
    pub unpriced: usize,
    pub unpriced_tokens: u64,
    pub unpriced_models: BTreeSet<String>,
}

/// Per-model list prices.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceTable {
    models: HashMap<String, ModelPrice>,
}

impl PriceTable {
    /// Parses LiteLLM's `model_prices_and_context_window.json`.
    pub fn parse(json: &[u8]) -> Result<Self, PricingError> {
        let rows: serde_json::Map<String, Value> = serde_json::from_slice(json)?;
        let models: HashMap<String, ModelPrice> = rows
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), ModelPrice::from_row(v.as_object()?)?)))
            .collect();
        if models.is_empty() {
            return Err(PricingError::NoRows);
        }
        Ok(Self { models })
    }

    pub fn len(&self) -> usize {
        self.models.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    fn lookup(&self, model: &str) -> Option<&ModelPrice> {
        self.models.get(model).or_else(|| {
            let (name, date) = model.rsplit_once('-')?;
            let dated = date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit());
            dated.then(|| self.models.get(name)).flatten()
        })
    }

    /// The request's cost in USD, or `None` when the table has no price for its model.
    pub fn cost(&self, model: &str, tokens: &Tokens) -> Option<f64> {
        Some(self.lookup(model)?.cost(tokens))
    }

    pub fn value(&self, records: &[Record]) -> Valuation {
        let mut v = Valuation::default();
        for r in records {
            match self.cost(&r.model, &r.tokens) {
                Some(usd) => {
                    v.usd += usd;
                    v.priced += 1;
                }
                None => {
                    v.unpriced += 1;
                    v.unpriced_tokens += r.tokens.total();
                    v.unpriced_models.insert(r.model.clone());
                }
            }
        }
        v
    }
}

/// How `PriceCache::refresh` got its table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// The download differed from the cache and replaced it.
    Updated,
    /// The download had the cached sha256; nothing was written.
    Unchanged,
    /// The download failed or did not parse; the cached table was used.
    Stale,
}

/// A price table and where it came from.
#[derive(Debug, Clone)]
pub struct Prices {
    pub table: PriceTable,
    pub sha256: String,
    /// The UTC day this table was first downloaded.
    pub since: Date,
    pub refresh: Refresh,
}

#[derive(Debug, Serialize, Deserialize)]
struct Meta {
    sha256: String,
    since: Date,
}

/// The last good price table on disk, keyed by its sha256.
#[derive(Debug, Clone)]
pub struct PriceCache {
    dir: PathBuf,
}

impl PriceCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `$XDG_CACHE_HOME/milestokens`, else `~/.cache/milestokens`.
    pub fn discover() -> Option<Self> {
        let base = match std::env::var_os("XDG_CACHE_HOME") {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => crate::claude::home_dir()?.join(".cache"),
        };
        Some(Self::new(base.join("milestokens")))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Downloads the table with `fetch` and returns it, falling back to the cache when the
    /// download fails. `today` is the UTC day recorded for a new table.
    pub fn refresh(
        &self,
        today: Date,
        fetch: impl FnOnce() -> Result<Vec<u8>, PricingError>,
    ) -> Result<Prices, PricingError> {
        let cached = self.cached();
        let fresh = fetch().and_then(|bytes| {
            let sha256 = sha256_hex(&bytes);
            let table = PriceTable::parse(&bytes)?;
            let known = cached.as_ref().filter(|(_, m)| m.sha256 == sha256);
            Ok(match known {
                Some((_, meta)) => (bytes, sha256, table, meta.since, Refresh::Unchanged),
                None => (bytes, sha256, table, today, Refresh::Updated),
            })
        });
        let (bytes, sha256, table, since, refresh) = match (fresh, cached) {
            (Ok(f), _) => f,
            (Err(e), Some((bytes, meta))) => {
                tracing::warn!(error = %e, "using the cached price table");
                let table = PriceTable::parse(&bytes)?;
                (bytes, meta.sha256, table, meta.since, Refresh::Stale)
            }
            (Err(e), None) => return Err(e),
        };
        if refresh == Refresh::Updated {
            self.write(TABLE_FILE, &bytes)?;
            let meta = serde_json::to_vec(&Meta {
                sha256: sha256.clone(),
                since,
            })?;
            self.write(META_FILE, &meta)?;
        }
        Ok(Prices {
            table,
            sha256,
            since,
            refresh,
        })
    }

    /// The cached table and its metadata, when both are readable and the table matches its hash.
    fn cached(&self) -> Option<(Vec<u8>, Meta)> {
        let bytes = fs::read(self.dir.join(TABLE_FILE)).ok()?;
        let meta: Meta = serde_json::from_slice(&fs::read(self.dir.join(META_FILE)).ok()?).ok()?;
        if sha256_hex(&bytes) != meta.sha256 {
            tracing::warn!("cached price table does not match its sha256; ignoring it");
            return None;
        }
        Some((bytes, meta))
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), PricingError> {
        let path = self.dir.join(name);
        let tmp = self.dir.join(format!("{name}.{}.tmp", std::process::id()));
        let err = |source| PricingError::Write {
            path: path.clone(),
            source,
        };
        fs::create_dir_all(&self.dir).map_err(err)?;
        fs::write(&tmp, bytes).map_err(err)?;
        fs::rename(&tmp, &path).map_err(err)
    }
}

/// GETs [`PRICES_URL`] with a timeout and a size cap.
pub fn download() -> Result<Vec<u8>, PricingError> {
    let fail = |e| PricingError::Fetch(Box::new(e));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let mut resp = agent.get(PRICES_URL).call().map_err(fail)?;
    resp.body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_vec()
        .map_err(fail)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
