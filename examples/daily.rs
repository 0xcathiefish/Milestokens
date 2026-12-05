//! Prints this machine's Claude Code usage per UTC day: `cargo run --example daily`.

use milestokens::{ClaudeCode, DailyReport};

fn main() -> anyhow::Result<()> {
    let claude = ClaudeCode::discover();
    let scan = claude.load()?;
    let mut report = DailyReport::new();
    report.add(&scan.records);
    print!("{}", report.table());
    println!(
        "{} transcripts, {} requests after dedupe ({} duplicates, {} advisor calls)",
        scan.stats.files,
        scan.records.len(),
        scan.stats.duplicates,
        scan.stats.advisor_calls
    );
    Ok(())
}
