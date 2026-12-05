use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use milestokens::structs::Record;
use milestokens::{
    Checkout, ClaudeCode, DailyCard, DailyReport, Ledger, PriceCache, StatsCard, update,
};
use tracing_subscriber::EnvFilter;

/// This machine's ledger name.
const DEVICE: &str = "MILESTOKENS_CURR_DEVICE";
/// The repository that receives the ledgers and cards: owner/repo, or a git URL.
const TARGET: &str = "MILESTOKENS_TARGET_REPO";

#[derive(Parser)]
#[command(version, about = "Token usage of AI coding tools, as pixel-art cards")]
struct Cli {
    /// Log what the scan saw (same as RUST_LOG=milestokens=debug).
    #[arg(long, short, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Record this machine's usage in its ledger in the repo MILESTOKENS_TARGET_REPO (owner/repo
    /// on GitHub over SSH, or a git URL) and push only that file with this machine's git; the
    /// repo's workflow draws the cards. Device name from MILESTOKENS_CURR_DEVICE.
    Report,
    /// Token usage per day, read from this machine's logs.
    /// Days are UTC+0 on every device.
    Daily {
        /// Print JSON (date -> source -> model -> totals) instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Draw stats.svg and daily.svg from every device's ledger: what the target repo's workflow
    /// runs. Reads no logs and downloads nothing.
    Render {
        /// Directory for stats.svg and daily.svg.
        #[arg(long, default_value = ".")]
        out: PathBuf,
        /// Directory of ledgers, one `<device>.jsonl` per device.
        #[arg(long, default_value = "data")]
        data: PathBuf,
        /// Draw the built-in sample data (the README previews and test baselines in
        /// assets/sample) instead of ledgers.
        #[arg(long)]
        sample: bool,
    },
    /// Print the GitHub Actions workflow that draws the cards; save it once in the target repo as
    /// .github/workflows/milestokens.yml.
    Workflow,
}

fn local_records() -> Result<Vec<Record>> {
    let claude = ClaudeCode::discover();
    tracing::debug!(roots = ?claude.roots(), "claude code roots");
    Ok(claude.load()?.records)
}

fn write_card(dir: &Path, name: &str, svg: &str) -> Result<()> {
    let path = dir.join(name);
    std::fs::write(&path, svg).with_context(|| format!("cannot write {}", path.display()))?;
    println!("{} {} bytes", path.display(), svg.len());
    Ok(())
}

fn today() -> Date {
    TimeZone::UTC.to_datetime(Timestamp::now()).date()
}

/// A non-empty environment variable.
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn report() -> Result<()> {
    let target = env(TARGET).with_context(|| {
        format!("set {TARGET}=owner/repo (e.g. in ~/.bashrc) to the repository for the cards")
    })?;
    let device = env(DEVICE).with_context(|| {
        format!("set {DEVICE}=<name> (e.g. in ~/.bashrc); it names this machine's ledger file")
    })?;
    Ledger::file_name(&device)?;
    let cache =
        PriceCache::discover().context("no cache directory (set XDG_CACHE_HOME or HOME)")?;
    let mut checkout = Checkout::new(&target, cache.dir());
    let scan = update::scan(today())?;
    print!("{}", update::report(&mut checkout, &device, &scan)?);
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter = if cli.verbose {
        EnvFilter::new("milestokens=debug")
    } else {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"))
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    match cli.command {
        Command::Report => report()?,
        Command::Daily { json } => {
            let mut report = DailyReport::new();
            report.add(&local_records()?);
            if json {
                println!("{}", report.to_json()?);
            } else {
                print!("{}", report.table());
            }
        }
        Command::Render { out, data, sample } => {
            if sample {
                std::fs::create_dir_all(&out)
                    .with_context(|| format!("cannot create {}", out.display()))?;
                write_card(&out, "stats.svg", &StatsCard::sample()?.render())?;
                write_card(&out, "daily.svg", &DailyCard::sample()?.render())?;
            } else {
                print!("{}", update::render(&data, &out, today())?);
            }
        }
        Command::Workflow => print!("{}", update::WORKFLOW),
    }
    Ok(())
}
