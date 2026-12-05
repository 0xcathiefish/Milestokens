mod common;

use jiff::civil::date;
use milestokens::structs::{DayUsage, Record, Source, Speed, Tokens};
use milestokens::{DailyCard, DailyReport};

#[test]
fn sample_matches_the_committed_preview_byte_for_byte() {
    common::assert_same(
        &DailyCard::sample().unwrap().render(),
        include_str!("../assets/sample/daily.svg"),
    );
}

#[test]
fn all_zero_days_and_a_single_day_still_render() {
    let zero = |d| DayUsage {
        date: d,
        claude: 0,
        codex: 0,
        gemini: 0,
    };
    let days: Vec<DayUsage> = (1..=30).map(|d| zero(date(2026, 11, d))).collect();
    let svg = DailyCard::new(days, false).unwrap().render();
    assert!(svg.contains("One block is 1 tokens"));
    assert!(!svg.contains("NaN") && !svg.contains("SAMPLE"));
    let one = DailyCard::new(vec![zero(date(2026, 12, 5))], false)
        .unwrap()
        .render();
    assert!(one.contains("today (12/05)"));
}

#[test]
fn a_report_fills_the_window_and_leaves_missing_days_at_zero() {
    let mut report = DailyReport::new();
    report.add(&[Record {
        source: Source::ClaudeCode,
        timestamp: "2026-12-04T10:00:00Z".parse().unwrap(),
        model: "claude-opus-5-5".into(),
        speed: Speed::Standard,
        tokens: Tokens {
            input: 5,
            cache_read: 95,
            ..Tokens::default()
        },
    }]);
    let card = DailyCard::from_report(&report, date(2026, 12, 5), 60).unwrap();
    assert_eq!(card.days().len(), 60);
    assert_eq!(card.days()[0].date, date(2026, 10, 7));
    assert_eq!(card.days()[58].claude, 100);
    assert_eq!(card.days().iter().map(DayUsage::total).sum::<u64>(), 100);
    assert!(!card.render().contains("SAMPLE DATA"));
}
