use crate::canvas::Canvas;

pub const CARD_W: i64 = 880;
pub const CARD_H: i64 = 440;

/// Card colours: ivory in light mode, espresso in dark mode, switched by `prefers-color-scheme`.
/// Elements carry `class="tk-<key>"`; the stylesheet maps each key to a fill.
#[derive(Debug, Clone)]
pub struct Theme {
    light: Vec<(&'static str, &'static str)>,
    dark: Vec<(&'static str, &'static str)>,
}

const IVORY: [(&str, &str); 9] = [
    ("bg", "#fcf9f0"),
    ("frame", "#d8cba9"),
    ("ink", "#2e2618"),
    ("muted", "#7d7058"),
    ("shadow", "#ece3cc"),
    ("bar", "#d4880f"),
    ("bar_hi", "#ffc23a"),
    ("track", "#efe4c8"),
    ("rule", "#e6dcc3"),
];
const ESPRESSO: [(&str, &str); 9] = [
    ("bg", "#2a1c12"),
    ("frame", "#5c4027"),
    ("ink", "#fbe8c2"),
    ("muted", "#b39169"),
    ("shadow", "#4b3320"),
    ("bar", "#ffc933"),
    ("bar_hi", "#fff0a0"),
    ("track", "#47311f"),
    ("rule", "#4a3322"),
];
/// Chart extras; series colours validated pairwise (and for colour-vision deficiency) on both surfaces.
const IVORY_CHART: [(&str, &str); 5] = [
    ("grid", "#efe9da"),
    ("axis", "#cdbf9e"),
    ("claude", "#c8581f"),
    ("codex", "#0f8a73"),
    ("gemini", "#6a4ce2"),
];
const ESPRESSO_CHART: [(&str, &str); 5] = [
    ("grid", "#3b291b"),
    ("axis", "#6a4a2e"),
    ("claude", "#e76624"),
    ("codex", "#00a888"),
    ("gemini", "#9887ef"),
];

impl Theme {
    /// The stats card's palette.
    pub fn card() -> Self {
        Self {
            light: IVORY.to_vec(),
            dark: ESPRESSO.to_vec(),
        }
    }

    /// The card palette plus gridlines, axis and one colour per tool.
    pub fn chart() -> Self {
        let mut t = Self::card();
        t.light.extend(IVORY_CHART);
        t.dark.extend(ESPRESSO_CHART);
        t
    }

    /// Fill attribute for a palette key.
    pub fn paint(&self, key: &str) -> String {
        format!(r#"class="tk-{key}""#)
    }

    pub fn css(&self) -> String {
        let rules = |pal: &[(&str, &str)]| -> String {
            pal.iter()
                .map(|(k, v)| format!(".tk-{k}{{fill:{v}}}"))
                .collect()
        };
        format!(
            "{}@media (prefers-color-scheme:dark){{{}}}",
            rules(&self.light),
            rules(&self.dark)
        )
    }

    pub fn background(&self) -> String {
        format!(
            r#"<rect width="{CARD_W}" height="{CARD_H}" {}/>"#,
            self.paint("bg")
        )
    }

    /// Pixel border with stepped corners, drawn on a 4px grid.
    pub fn frame(&self) -> String {
        let (gw, gh, i) = (CARD_W / 4, CARD_H / 4, 3);
        let paint = self.paint("frame");
        let mut c = Canvas::new();
        for x in (i + 2)..(gw - i - 2) {
            c.set(x, i, &paint);
            c.set(x, gh - i - 1, &paint);
        }
        for y in (i + 2)..(gh - i - 2) {
            c.set(i, y, &paint);
            c.set(gw - i - 1, y, &paint);
        }
        for (x, y) in [
            (i + 1, i + 1),
            (gw - i - 2, i + 1),
            (i + 1, gh - i - 2),
            (gw - i - 2, gh - i - 2),
            (i - 1, i - 1),
            (gw - i, i - 1),
            (i - 1, gh - i),
            (gw - i, gh - i),
        ] {
            c.set(x, y, &paint);
        }
        format!(r#"<g transform="scale(4)">{}</g>"#, c.svg())
    }

    /// The root `<svg>` of a card. `head` holds `<title>`, `<desc>` and `<defs>`.
    pub fn document(&self, head: &str, css: &str, content: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {CARD_W} {CARD_H}" width="{CARD_W}" height="{CARD_H}" shape-rendering="crispEdges" role="img">{head}<style>{css}</style>{content}</svg>
"#
        )
    }
}
