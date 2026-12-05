mod common;

use milestokens::StatsCard;
use milestokens::structs::Tokens;

#[test]
fn sample_matches_the_committed_preview_byte_for_byte() {
    common::assert_same(
        &StatsCard::sample().unwrap().render(),
        include_str!("../assets/sample/stats.svg"),
    );
}

#[test]
fn zero_usage_renders_without_dividing_by_zero() {
    let svg = StatsCard::new(Tokens::default(), 0).render();
    assert!(svg.contains("<title>Token usage: 0 tokens all time, about $0 at API prices</title>"));
    assert!(!svg.contains("NaN"));
}
