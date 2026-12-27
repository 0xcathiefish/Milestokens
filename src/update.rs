//! One update, in two halves that run in different places.
//!
//! * `report` runs on each device: it reads this machine's logs, prices them, folds them into this
//!   device's ledger in milestokens' clone of the target repository and pushes that one file with
//!   this machine's git. The ledger there is the history, so a reinstalled machine whose logs are
//!   gone loses nothing. If another device pushes in between, it syncs again and redoes the merge,
//!   at most `TRIES` times. It never draws cards.
//! * `render` draws both cards from a directory of ledgers. The target repository's GitHub Actions
//!   workflow runs it after each ledger push and once a day; it needs no logs and no prices, since
//!   each ledger line already holds its value.
//!
//! Nothing here writes to stdout: each returns a summary for the caller to print.

use std::fmt;
use std::path::{Path, PathBuf};

use jiff::civil::Date;

use crate::checkout::{Checkout, CheckoutError, DIR, Pushed};
use crate::claude::{ClaudeCode, ClaudeError};
use crate::codex::{Codex, CodexError};
use crate::daily_card::{DailyCard, DailyCardError};
use crate::ledger::{Ledger, LedgerError, Ledgers, Merge, Totals};
use crate::pricing::{PriceCache, PricingError, Refresh, download};
use crate::report::DailyReport;
use crate::stats_card::StatsCard;
use crate::structs::{Daily, Record};

/// Days on the daily card, today included.
pub const DAILY_WINDOW: usize = 60;
/// Syncs and merges before `report` gives up on a branch other devices keep moving.
pub const TRIES: usize = 3;
/// Where the target repository keeps the workflow that draws the cards.
pub const WORKFLOW_PATH: &str = ".github/workflows/milestokens.yml";
/// The workflow to copy there once.
pub const WORKFLOW: &str = include_str!("../assets/workflow/milestokens.yml");

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Claude(#[from] ClaudeError),
    #[error(transparent)]
    Codex(#[from] CodexError),
    #[error("no cache directory for prices (set XDG_CACHE_HOME or HOME)")]
    NoCacheDir,
    #[error("no price table downloaded or cached; nothing was changed")]
    Prices(#[source] PricingError),
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error(transparent)]
    Card(#[from] DailyCardError),
    #[error(transparent)]
    Checkout(#[from] CheckoutError),
    #[error("other commits kept landing on {repo}; tried {TRIES} times, nothing was pushed")]
    Busy { repo: String },
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// This machine's usage, priced.
#[derive(Debug, Clone)]
pub struct Scan {
    /// date -> source -> model -> totals with USD.
    pub days: Daily,
    /// sha256 of the price table that priced them.
    pub prices_sha256: String,
    /// One line on the price table.
    pub prices_note: String,
}

/// What `report` did, one line per step when displayed.
#[derive(Debug, Clone)]
pub struct Reported {
    pub prices_note: String,
    /// This device's ledger, as a path inside the target repository.
    pub ledger: String,
    pub merge: Merge,
    pub ledger_changed: bool,
    pub repo: String,
    pub branch: String,
    /// The new commit, or `None` when the repository already held this ledger.
    pub commit: Option<String>,
    /// Every ledger in the repository after the push, summed: what the cards will show.
    pub totals: Totals,
    pub ledgers: usize,
    /// The repository has no `WORKFLOW_PATH`, so nothing draws the cards.
    pub workflow_missing: bool,
}

/// What `render` drew.
#[derive(Debug, Clone)]
pub struct Rendered {
    /// (path, bytes) of each card.
    pub cards: Vec<(PathBuf, usize)>,
    pub totals: Totals,
    pub ledgers: usize,
}

/// Every request in this machine's logs: Claude Code, then Codex.
pub fn local_records() -> Result<Vec<Record>, UpdateError> {
    let claude = ClaudeCode::discover();
    tracing::debug!(roots = ?claude.roots(), "claude code roots");
    let mut records = claude.load()?.records;
    let codex = Codex::discover();
    tracing::debug!(roots = ?codex.roots(), "codex roots");
    records.extend(codex.load()?.records);
    Ok(records)
}

/// Reads this machine's logs and prices each request with the current price table.
pub fn scan(today: Date) -> Result<Scan, UpdateError> {
    let records = local_records()?;

    let cache = PriceCache::discover().ok_or(UpdateError::NoCacheDir)?;
    let prices = cache
        .refresh(today, download)
        .map_err(UpdateError::Prices)?;
    let mut fresh = DailyReport::new();
    fresh.add_priced(&records, &prices.table);

    let how = match prices.refresh {
        Refresh::Updated => "new table, cached",
        Refresh::Unchanged => "same sha256 as the cache, skipped",
        Refresh::Stale => "download failed, using the cache",
    };
    let prices_note = format!(
        "prices: {} models, sha256 {}, since {} ({how})",
        prices.table.len(),
        &prices.sha256[..12.min(prices.sha256.len())],
        prices.since
    );
    Ok(Scan {
        days: fresh.days().clone(),
        prices_sha256: prices.sha256,
        prices_note,
    })
}

/// Folds `scan` into this device's ledger in the target repository and pushes only that file.
pub fn report(checkout: &mut Checkout, device: &str, scan: &Scan) -> Result<Reported, UpdateError> {
    let ledger = format!("{DIR}/data/{}", Ledger::file_name(device)?);
    for _ in 0..TRIES {
        let base = checkout.sync()?;
        let data = checkout.folder().join("data");
        let mut own = Ledger::open(Ledger::path_for(&data, device)?)?;
        let merge = own.merge(&scan.days, &scan.prices_sha256);
        let ledger_changed = own.save()?;
        let all = Ledgers::load(&data)?;
        let message = format!("milestokens: {device} ledger");
        let commit = match checkout.publish(&base, &[ledger.as_str()], &message)? {
            Pushed::Moved => {
                tracing::info!(
                    repo = checkout.url(),
                    "another commit landed first; syncing again"
                );
                continue;
            }
            Pushed::Unchanged => None,
            Pushed::Committed(sha) => Some(sha),
        };
        return Ok(Reported {
            prices_note: scan.prices_note.clone(),
            ledger,
            merge,
            ledger_changed,
            repo: checkout.url().to_owned(),
            branch: checkout.branch().to_owned(),
            commit,
            totals: all.totals(),
            ledgers: all.len(),
            workflow_missing: !checkout.dir().join(WORKFLOW_PATH).is_file(),
        });
    }
    Err(UpdateError::Busy {
        repo: checkout.url().to_owned(),
    })
}

/// Draws both cards from every `*.jsonl` ledger in `data` into `out`; `today` ends the daily card.
pub fn render(data: &Path, out: &Path, today: Date) -> Result<Rendered, UpdateError> {
    let all = Ledgers::load(data)?;
    let totals = all.totals();
    if totals.unpriced_tokens > 0 {
        tracing::warn!(
            tokens = totals.unpriced_tokens,
            models = ?totals.unpriced_models,
            "no list price; left out of the value"
        );
    }
    let daily =
        DailyCard::from_report(&DailyReport::from_days(all.daily()), today, DAILY_WINDOW)?.render();
    let stats = StatsCard::new(totals.tokens, totals.usd.round() as u64).render();
    let cards = vec![
        write(out, "daily.svg", &daily)?,
        write(out, "stats.svg", &stats)?,
    ];
    Ok(Rendered {
        cards,
        totals,
        ledgers: all.len(),
    })
}

fn write(dir: &Path, name: &str, svg: &str) -> Result<(PathBuf, usize), UpdateError> {
    let path = dir.join(name);
    let err = |source| UpdateError::Write {
        path: path.clone(),
        source,
    };
    std::fs::create_dir_all(dir).map_err(err)?;
    std::fs::write(&path, svg).map_err(err)?;
    Ok((path, svg.len()))
}

/// The value line, with a warning first when some models have no list price.
fn value_lines(f: &mut fmt::Formatter<'_>, t: &Totals, ledgers: usize) -> fmt::Result {
    if t.unpriced_tokens > 0 {
        let models: Vec<&str> = t.unpriced_models.iter().map(String::as_str).collect();
        writeln!(
            f,
            "warning: {} tokens of models without a list price are left out of the value: {}",
            t.unpriced_tokens,
            models.join(", ")
        )?;
    }
    writeln!(
        f,
        "value ${:.2} over {} requests from {ledgers} ledger(s)",
        t.usd, t.requests
    )
}

impl fmt::Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.prices_note)?;
        let m = &self.merge;
        writeln!(
            f,
            "{}: {} added, {} updated, {} unchanged, {} kept (fewer tokens in the logs); {}",
            self.ledger,
            m.added,
            m.updated,
            m.unchanged,
            m.kept,
            if self.ledger_changed {
                "changed"
            } else {
                "same content"
            }
        )?;
        let (repo, branch) = (&self.repo, &self.branch);
        match &self.commit {
            Some(sha) => writeln!(
                f,
                "pushed {} to {repo} {branch}; its workflow redraws the cards",
                &sha[..7.min(sha.len())]
            )?,
            None => writeln!(f, "{repo} {branch} already has this ledger; no commit")?,
        }
        value_lines(f, &self.totals, self.ledgers)?;
        if self.workflow_missing {
            writeln!(
                f,
                "note: {repo} has no {WORKFLOW_PATH}, so nothing draws the cards; add it once with the output of `milestokens workflow`"
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for Rendered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (path, bytes) in &self.cards {
            writeln!(f, "{} {bytes} bytes", path.display())?;
        }
        value_lines(f, &self.totals, self.ledgers)
    }
}
