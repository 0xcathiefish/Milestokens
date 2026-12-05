use jiff::tz::TimeZone;

use crate::numfmt::Count;
use crate::pricing::PriceTable;
use crate::structs::{Bucket, Daily, Record, Tokens};

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("cannot serialise the report")]
    Json(#[from] serde_json::Error),
}

/// Usage per UTC day. Every device uses the same UTC+0 boundary, so their data adds up.
#[derive(Debug, Clone, Default)]
pub struct DailyReport {
    days: Daily,
}

impl DailyReport {
    pub fn new() -> Self {
        Self::default()
    }

    /// A report over days already summed, e.g. read back from ledgers.
    pub fn from_days(days: Daily) -> Self {
        Self { days }
    }

    pub fn add(&mut self, records: &[Record]) {
        self.add_with(records, |_| None);
    }

    /// Like `add`, and prices each request; a bucket with an unpriced request stays unpriced.
    pub fn add_priced(&mut self, records: &[Record], prices: &PriceTable) {
        self.add_with(records, |r| prices.cost(&r.model, &r.tokens));
    }

    fn add_with(&mut self, records: &[Record], cost: impl Fn(&Record) -> Option<f64>) {
        for r in records {
            let date = TimeZone::UTC.to_datetime(r.timestamp).date().to_string();
            let b = self
                .days
                .entry(date)
                .or_default()
                .entry(r.source.id().to_owned())
                .or_default()
                .entry(r.model.clone())
                .or_default();
            let one = Bucket {
                tokens: r.tokens,
                requests: 1,
                usd: cost(r),
            };
            if b.requests == 0 {
                *b = one;
            } else {
                b.add(&one);
            }
        }
    }

    pub fn days(&self) -> &Daily {
        &self.days
    }

    pub fn to_json(&self) -> Result<String, ReportError> {
        Ok(serde_json::to_string_pretty(&self.days)?)
    }

    pub fn table(&self) -> String {
        const HEAD: [&str; 7] = [
            "Date",
            "Input",
            "Output",
            "Cache read",
            "Cache write",
            "Total",
            "Models",
        ];
        let mut rows: Vec<[String; 7]> = Vec::new();
        let mut sum = Tokens::default();
        for (date, sources) in &self.days {
            let mut t = Tokens::default();
            let mut models = Vec::new();
            for buckets in sources.values() {
                for (model, b) in buckets {
                    t.add(&b.tokens);
                    models.push(model.trim_start_matches("claude-").to_owned());
                }
            }
            sum.add(&t);
            rows.push(row(date, &t, models.join(", ")));
        }
        rows.push(row("Total", &sum, String::new()));
        let widths: Vec<usize> = (0..HEAD.len())
            .map(|i| {
                rows.iter()
                    .map(|r| r[i].len())
                    .chain([HEAD[i].len()])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let render = |cells: &[String]| -> String {
            let line: Vec<String> = cells
                .iter()
                .enumerate()
                .map(|(i, c)| match i {
                    0 => format!("{c:<w$}", w = widths[i]),
                    6 => c.clone(),
                    _ => format!("{c:>w$}", w = widths[i]),
                })
                .collect();
            format!("{}\n", line.join("  ").trim_end())
        };
        let mut out = render(&HEAD.map(String::from));
        let rule = "-".repeat(widths.iter().sum::<usize>() + 2 * (widths.len() - 1));
        let last = rows.len() - 1;
        for (i, r) in rows.iter().enumerate() {
            if i == last {
                out.push_str(&rule);
                out.push('\n');
            }
            out.push_str(&render(r));
        }
        out
    }
}

fn row(label: &str, t: &Tokens, models: String) -> [String; 7] {
    [
        label.to_owned(),
        Count(t.input).grouped(),
        Count(t.output).grouped(),
        Count(t.cache_read).grouped(),
        Count(t.cache_write()).grouped(),
        Count(t.total()).grouped(),
        models,
    ]
}
