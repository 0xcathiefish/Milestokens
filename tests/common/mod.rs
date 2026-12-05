/// Asserts byte equality, reporting the first difference with context instead of both documents.
pub fn assert_same(actual: &str, expected: &str) {
    if actual == expected {
        return;
    }
    let at = actual
        .bytes()
        .zip(expected.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(actual.len().min(expected.len()));
    let window = |s: &str| {
        let start = at.saturating_sub(80);
        let end = (at + 80).min(s.len());
        String::from_utf8_lossy(&s.as_bytes()[start..end]).into_owned()
    };
    panic!(
        "differs at byte {at} (lengths {} vs {})\n  actual:   …{}…\n  expected: …{}…",
        actual.len(),
        expected.len(),
        window(actual),
        window(expected)
    );
}
