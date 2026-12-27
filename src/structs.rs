use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    ClaudeCode,
    Codex,
}

impl Source {
    pub fn id(self) -> &'static str {
        match self {
            Source::ClaudeCode => "claude-code",
            Source::Codex => "codex",
        }
    }
}

/// Service speed tier. Ordered so that a larger value wins when duplicates collapse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Speed {
    #[default]
    Unspecified,
    Standard,
    Fast,
}

impl Speed {
    pub fn parse(s: Option<&str>) -> Speed {
        match s {
            Some("fast") => Speed::Fast,
            Some("standard") => Speed::Standard,
            _ => Speed::Unspecified,
        }
    }
}

/// Token counts. Cache writes keep their TTL split: one-hour writes are priced higher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

impl Tokens {
    pub fn cache_write(&self) -> u64 {
        self.cache_write_5m + self.cache_write_1h
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write()
    }

    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write_5m += o.cache_write_5m;
        self.cache_write_1h += o.cache_write_1h;
    }
}

/// One deduplicated model request.
#[derive(Debug, Clone)]
pub struct Record {
    pub source: Source,
    pub timestamp: jiff::Timestamp,
    pub model: String,
    pub speed: Speed,
    pub tokens: Tokens,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    #[serde(flatten)]
    pub tokens: Tokens,
    pub requests: u64,
    /// Cost at API list prices; `None` when unpriced (the model has no price, or no pricing ran).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
}

impl Bucket {
    /// Adds counts; the sum is priced only when both sides are.
    pub fn add(&mut self, o: &Bucket) {
        self.tokens.add(&o.tokens);
        self.requests += o.requests;
        self.usd = self.usd.zip(o.usd).map(|(a, b)| a + b);
    }
}

/// date -> source -> model -> totals. Fast and standard requests share the model's bucket.
pub type Daily = BTreeMap<String, BTreeMap<String, BTreeMap<String, Bucket>>>;

/// Tokens of one UTC day per tool, as the daily card stacks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayUsage {
    pub date: jiff::civil::Date,
    pub claude: u64,
    pub codex: u64,
    pub gemini: u64,
}

impl DayUsage {
    pub fn series(&self) -> [u64; 3] {
        [self.claude, self.codex, self.gemini]
    }

    pub fn total(&self) -> u64 {
        self.claude + self.codex + self.gemini
    }
}
