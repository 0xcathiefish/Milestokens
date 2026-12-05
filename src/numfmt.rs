/// A token count, formatted the way the cards print it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count(pub u64);

impl Count {
    /// `1,423,567,890`
    pub fn grouped(self) -> String {
        let s = self.0.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (i, ch) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }

    /// Three significant digits and a unit letter: `1.42B`, `21.9M`, `412K`, `999`.
    pub fn short(self) -> String {
        let n = self.0 as f64;
        for (div, suffix) in [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")] {
            if n >= div {
                let v = n / div;
                let digits = if v < 10.0 {
                    format!("{v:.2}")
                } else if v < 100.0 {
                    format!("{v:.1}")
                } else {
                    format!("{v:.0}")
                };
                return digits + suffix;
            }
        }
        self.0.to_string()
    }

    /// `short()` with the unit letter set one blank apart, so `B` never reads as `8`.
    pub fn short_spaced(self) -> String {
        spaced(&self.short())
    }
}

/// Puts one blank before a trailing unit letter.
pub fn spaced(s: &str) -> String {
    match s.chars().last() {
        Some(last) if last.is_alphabetic() => {
            format!("{} {last}", &s[..s.len() - last.len_utf8()])
        }
        _ => s.to_owned(),
    }
}
