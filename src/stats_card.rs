use serde::Deserialize;

use crate::font::PixelFont;
use crate::numfmt::Count;
use crate::structs::Tokens;
use crate::theme::{CARD_H, Theme};

/// Robot and coin artwork (SVG fragments and animation CSS, edited by hand); it does not depend on data.
const ROBOT_BODY: &str = include_str!("../assets/robot/body.svgfrag");
const ROBOT_DEFS: &str = include_str!("../assets/robot/defs.svgfrag");
const ROBOT_CSS: &str = include_str!("../assets/robot/anim.css");
const COIN_FRAMES: &str = include_str!("../assets/robot/coin.svgfrag");
const SAMPLE_JSON: &str = include_str!("../assets/sample/stats.json");

const ROBOT_X: i64 = 20;
const ROBOT_Y: i64 = 44;
const ROBOT_PX: i64 = 352;
const ROBOT_GRID: i64 = 176;
/// Data column.
const X0: i64 = 396;
const XR: i64 = 852;
const TILE_W: i64 = 218;
const TILE_GAP: i64 = 20;

#[derive(Debug, thiserror::Error)]
pub enum StatsCardError {
    #[error("bad sample data")]
    SampleJson(#[from] serde_json::Error),
}

#[derive(Deserialize)]
struct SampleFile {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    value_usd: u64,
}

/// The steam-engine robot beside all-time totals, the four token kinds and the API-equivalent value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsCard {
    tokens: Tokens,
    value_usd: u64,
}

impl StatsCard {
    /// `value_usd` is what the tokens would cost at API list prices, in whole dollars.
    pub fn new(tokens: Tokens, value_usd: u64) -> Self {
        Self { tokens, value_usd }
    }

    /// The placeholder data of the README preview, `assets/sample/stats.json`.
    pub fn sample() -> Result<Self, StatsCardError> {
        let s: SampleFile = serde_json::from_str(SAMPLE_JSON)?;
        let tokens = Tokens {
            input: s.input,
            output: s.output,
            cache_read: s.cache_read,
            cache_write_5m: s.cache_write,
            cache_write_1h: 0,
        };
        Ok(Self::new(tokens, s.value_usd))
    }

    pub fn render(&self) -> String {
        let theme = Theme::card();
        let content = format!(
            r#"{}{}<g clip-path="url(#robotzone)"><svg x="{ROBOT_X}" y="{ROBOT_Y}" width="{ROBOT_PX}" height="{ROBOT_PX}" viewBox="0 0 {ROBOT_GRID} {ROBOT_GRID}" overflow="visible">{ROBOT_BODY}</svg></g>{}"#,
            theme.background(),
            theme.frame(),
            self.stats(&theme)
        );
        let css = format!(
            "{}{ROBOT_CSS}@media (prefers-reduced-motion:reduce){{g{{animation:none!important}}}}",
            theme.css()
        );
        theme.document(&self.head(), &css, &content)
    }

    fn stats(&self, theme: &Theme) -> String {
        let font = PixelFont::regular();
        let (ink, muted, shadow) = (
            theme.paint("ink"),
            theme.paint("muted"),
            theme.paint("shadow"),
        );
        let total = self.tokens.total();
        let mut out = String::new();

        out += &font.path("TOTAL TOKENS", X0, 40, 2, &muted, 2);
        out += &font.path_right("ALL TIME", XR, 40, 2, &muted, 2);
        let big = Count(total).short_spaced();
        out += &font.path(&big, X0 + 4, 68, 9, &shadow, 1);
        out += &font.path(&big, X0, 64, 9, &ink, 1);
        out += &font.path(&Count(total).grouped(), X0, 140, 2, &muted, 1);

        let tiles = [
            ("INPUT", self.tokens.input),
            ("OUTPUT", self.tokens.output),
            ("CACHE READ", self.tokens.cache_read),
            ("CACHE WRITE", self.tokens.cache_write()),
        ];
        for (k, (label, v)) in tiles.into_iter().enumerate() {
            let cx = X0 + (k as i64 % 2) * (TILE_W + TILE_GAP);
            let cy = 176 + (k as i64 / 2) * 72;
            let share = if total > 0 {
                v as f64 / total as f64
            } else {
                0.0
            };
            out += &font.path(label, cx, cy, 2, &muted, 2);
            out += &font.path(&Count(v).short_spaced(), cx, cy + 20, 3, &ink, 1);
            out += &font.path_right(&percent(share), cx + TILE_W, cy + 27, 2, &muted, 1);
            out += &pixel_bar(theme, cx, cy + 46, TILE_W, share);
        }

        let rule = theme.paint("rule");
        for x in (X0..XR).step_by(8) {
            out += &format!(r#"<rect x="{x}" y="338" width="4" height="2" {rule}/>"#);
        }
        let vy = 360;
        out += &format!(
            r#"<g transform="translate({} {}) scale(2)">{COIN_FRAMES}</g>"#,
            X0 + 12,
            vy + 14
        );
        let usd = format!("${}", Count(self.value_usd).grouped());
        out += &font.path(&usd, X0 + 34 + 3, vy + 3, 4, &shadow, 1);
        out += &font.path(&usd, X0 + 34, vy, 4, &ink, 1);
        out += &font.path_right("EQUIVALENT VALUE", XR, vy + 7, 2, &muted, 2);
        out
    }

    fn head(&self) -> String {
        let t = &self.tokens;
        format!(
            r#"<title>Token usage: {} tokens all time, about ${} at API prices</title><desc>Input {}; output {}; cache read {}; cache write {}.</desc><defs>{ROBOT_DEFS}<clipPath id="robotzone"><rect x="16" y="16" width="{}" height="{}"/></clipPath></defs>"#,
            Count(t.total()).grouped(),
            Count(self.value_usd).grouped(),
            Count(t.input).grouped(),
            Count(t.output).grouped(),
            Count(t.cache_read).grouped(),
            Count(t.cache_write()).grouped(),
            X0 - 24,
            CARD_H - 32
        )
    }
}

fn percent(share: f64) -> String {
    let p = 100.0 * share;
    if p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

/// Segmented meter. The last lit block fills in 2px steps, so small shares stay honest; any
/// nonzero share shows at least 2px.
fn pixel_bar(theme: &Theme, x: i64, y: i64, w: i64, share: f64) -> String {
    const BLOCK: i64 = 8;
    const GAP: i64 = 2;
    const H: i64 = 8;
    let (track, bar, hi) = (
        theme.paint("track"),
        theme.paint("bar"),
        theme.paint("bar_hi"),
    );
    let n = (w + GAP) / (BLOCK + GAP);
    let lit = share * n as f64;
    let full = lit.trunc() as i64;
    let part = lit - full as f64;
    let mut out = String::new();
    for i in 0..n {
        let bx = x + i * (BLOCK + GAP);
        out += &format!(r#"<rect x="{bx}" y="{y}" width="{BLOCK}" height="{H}" {track}/>"#);
        let fw = if i < full {
            BLOCK
        } else if i == full && part > 0.0 {
            ((part * BLOCK as f64 / 2.0).round_ties_even() as i64 * 2).max(2)
        } else {
            0
        };
        if fw > 0 {
            out += &format!(r#"<rect x="{bx}" y="{y}" width="{fw}" height="{H}" {bar}/>"#);
            out += &format!(r#"<rect x="{bx}" y="{y}" width="{fw}" height="2" {hi}/>"#);
        }
    }
    out
}
