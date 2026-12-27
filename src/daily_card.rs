use jiff::ToSpan;
use jiff::civil::Date;
use serde::Deserialize;

use crate::font::PixelFont;
use crate::numfmt::Count;
use crate::report::DailyReport;
use crate::structs::DayUsage;
use crate::theme::Theme;

/// Stack order bottom to top: palette key, legend name, name in prose.
const SERIES: [(&str, &str, &str); 3] = [
    ("claude", "CLAUDE CODE", "Claude Code"),
    ("codex", "CODEX", "Codex"),
    ("gemini", "GEMINI", "Gemini"),
];
/// Report sources feeding each series.
const SOURCES: [&str; 3] = ["claude-code", "codex", "gemini"];

const LM: i64 = 36;
const RM: i64 = 844;
const BASE: i64 = 360;
const PLOT_H: i64 = 260;
const BLK: i64 = 8;
const GAP: i64 = 2;
const PER_ROW: i64 = 1;
const ROW: i64 = BLK + GAP;
const COL: i64 = PER_ROW * BLK + (PER_ROW - 1) * GAP;
const GRID_ROWS: i64 = PLOT_H / ROW;
/// Tallest column, so the peak label clears the unit line.
const MAX_ROWS: i64 = GRID_ROWS - 3;

const ANIM_CSS: &str = concat!(
    ".wip{opacity:.5}",
    ".rise{animation:rise .5s steps(4,end) both}",
    "@keyframes rise{from{opacity:0;transform:translateY(16px)}}",
    ".blink{animation:blink 1.2s step-end infinite}",
    "@keyframes blink{50%{opacity:0}}",
    "@media (prefers-reduced-motion:reduce){*{animation:none!important}}",
);

const SAMPLE_JSON: &str = include_str!("../assets/sample/daily.json");

#[derive(Debug, thiserror::Error)]
pub enum DailyCardError {
    #[error("the daily card needs at least one day")]
    NoDays,
    #[error("bad sample data")]
    SampleJson(#[from] serde_json::Error),
    #[error("bad date in the sample or the window")]
    Date(#[from] jiff::Error),
}

#[derive(Deserialize)]
struct SampleFile {
    days: Vec<SampleDay>,
}

#[derive(Deserialize)]
struct SampleDay {
    date: String,
    claude: u64,
    codex: u64,
    gemini: u64,
}

/// Daily tokens as pixel columns: one column per day, one block per `unit` tokens, stacked by tool.
/// The last day is today, still counting.
#[derive(Debug, Clone)]
pub struct DailyCard {
    days: Vec<DayUsage>,
    sample: bool,
}

impl DailyCard {
    /// `sample` prints "SAMPLE DATA" on the card.
    pub fn new(days: Vec<DayUsage>, sample: bool) -> Result<Self, DailyCardError> {
        if days.is_empty() {
            return Err(DailyCardError::NoDays);
        }
        Ok(Self { days, sample })
    }

    /// The placeholder data of the README preview, `assets/sample/daily.json`.
    pub fn sample() -> Result<Self, DailyCardError> {
        let file: SampleFile = serde_json::from_str(SAMPLE_JSON)?;
        let days = file
            .days
            .into_iter()
            .map(|d| {
                Ok(DayUsage {
                    date: d.date.parse()?,
                    claude: d.claude,
                    codex: d.codex,
                    gemini: d.gemini,
                })
            })
            .collect::<Result<Vec<_>, jiff::Error>>()?;
        Self::new(days, true)
    }

    /// The `n` days ending with `end`, from a report; missing days are zero.
    pub fn from_report(report: &DailyReport, end: Date, n: usize) -> Result<Self, DailyCardError> {
        let mut days = Vec::with_capacity(n);
        for back in (0..n as i64).rev() {
            let date = end.checked_sub(back.days())?;
            let mut series = [0u64; 3];
            if let Some(sources) = report.days().get(&date.to_string()) {
                for (slot, source) in series.iter_mut().zip(SOURCES) {
                    *slot = sources
                        .get(source)
                        .map(|models| models.values().map(|b| b.tokens.total()).sum())
                        .unwrap_or(0);
                }
            }
            days.push(DayUsage {
                date,
                claude: series[0],
                codex: series[1],
                gemini: series[2],
            });
        }
        Self::new(days, false)
    }

    pub fn days(&self) -> &[DayUsage] {
        &self.days
    }

    pub fn render(&self) -> String {
        let theme = Theme::chart();
        let (body, unit) = self.chart(&theme);
        let content = format!("{}{}{}", theme.background(), theme.frame(), body);
        let css = format!("{}{ANIM_CSS}", theme.css());
        theme.document(&self.head(unit), &css, &content)
    }

    fn chart(&self, theme: &Theme) -> (String, f64) {
        let font = PixelFont::regular();
        let (ink, muted) = (theme.paint("ink"), theme.paint("muted"));
        let n = self.days.len();
        let totals: Vec<u64> = self.days.iter().map(DayUsage::total).collect();
        let unit = pick_unit(totals.iter().copied().max().unwrap_or(0) as f64);
        let mut out = String::new();

        out += &font.path("DAILY TOKENS", LM, 40, 2, &muted, 2);
        let (first, last) = (self.days[0].date, self.days[n - 1].date);
        let span = format!("{} - {}", month_day(first), month_day(last));
        out += &font.path_right(&span, RM, 40, 2, &muted, 2);

        let (mut lx, ly) = (LM, 62);
        for (i, (key, name, _)) in SERIES.iter().enumerate() {
            let total: u64 = self.days.iter().map(|d| d.series()[i]).sum();
            out += &format!(
                r#"<rect x="{lx}" y="{}" width="10" height="10" {}/>"#,
                ly + 2,
                theme.paint(key)
            );
            out += &font.path(name, lx + 18, ly, 2, &ink, 1);
            let tx = lx + 18 + font.width(name, 2, 1) + 10;
            let value = Count(total).short_spaced();
            out += &font.path(&value, tx, ly, 2, &muted, 1);
            lx = tx + font.width(&value, 2, 1) + 32;
        }
        let legend_unit = format!("1 BLOCK = {}", axis_labels(&[unit])[0]);
        out += &PixelFont::tiny().path(&legend_unit, LM, ly + 21, 2, &muted, 1);

        let step = tick_rows(unit).unwrap_or(GRID_ROWS);
        let ticks: Vec<i64> = (0..=GRID_ROWS).step_by(step as usize).collect();
        let values: Vec<f64> = ticks.iter().map(|t| (t * PER_ROW) as f64 * unit).collect();
        let labels = axis_labels(&values);
        let widest = labels
            .iter()
            .map(|s| font.width(s, 2, 1))
            .max()
            .unwrap_or(0);
        let gx0 = LM + widest + 10;
        for (t, label) in ticks.iter().zip(&labels) {
            let y = BASE - ROW * t;
            if *t > 0 {
                out += &format!(
                    r#"<rect x="{gx0}" y="{}" width="{}" height="1" {}/>"#,
                    y + 1,
                    RM - gx0,
                    theme.paint("grid")
                );
            }
            let ly = if *t > 0 { y - 6 } else { y - 13 };
            out += &font.path_right(label, gx0 - 10, ly, 2, &muted, 1);
        }
        out += &format!(
            r#"<rect x="{gx0}" y="{BASE}" width="{}" height="1" {}/>"#,
            RM - gx0,
            theme.paint("axis")
        );

        // Columns span the plot; leftover pixels spread over the gaps.
        let x0 = gx0 + 8;
        let pitch = if n > 1 {
            (RM - COL - x0) as f64 / (n - 1) as f64
        } else {
            0.0
        };
        let xs: Vec<i64> = (0..n)
            .map(|i| x0 + (i as f64 * pitch).round_ties_even() as i64)
            .collect();
        for (i, day) in self.days.iter().enumerate() {
            let today = i == n - 1;
            let class = if today { "rise wip" } else { "rise" };
            let blocks = split_blocks(day.series(), unit);
            out += &format!(
                r#"<g class="{class}" style="animation-delay:{}ms">{}</g>"#,
                i * 18,
                column(theme, xs[i], blocks, today)
            );
        }

        if let Some(pi) = peak_index(&totals[..n - 1]) {
            let label = Count(totals[pi]).short_spaced();
            let lw = font.width(&label, 2, 1);
            let top = BASE - ROW * col_rows(split_blocks(self.days[pi].series(), unit)) + GAP;
            let lx = (xs[pi] + COL / 2 - lw.div_euclid(2)).max(gx0).min(RM - lw);
            out += &font.path(&label, lx, top - 22, 2, &ink, 1);
        }

        // Weekly x labels counted back from today; one that would touch its right neighbour is skipped.
        let mut right = RM + 999;
        for i in (0..n).rev().step_by(7) {
            let s = if i == n - 1 {
                "TODAY".to_owned()
            } else {
                self.days[i].date.strftime("%m/%d").to_string()
            };
            let sw = font.width(&s, 2, 1);
            let sx = (xs[i] + COL / 2 - sw.div_euclid(2)).max(gx0).min(RM - sw);
            if sx + sw + 12 > right {
                continue;
            }
            out += &font.path(&s, sx, BASE + 12, 2, &muted, 1);
            right = sx;
        }

        if self.sample {
            out += &font.path("SAMPLE DATA", LM, 398, 2, &muted, 2);
        }
        (out, unit)
    }

    /// `<title>` and `<desc>`: an `<img>` on GitHub has no hover, so the numbers live here.
    fn head(&self, unit: f64) -> String {
        let (first, last) = (self.days[0].date, self.days[self.days.len() - 1].date);
        let totals: Vec<String> = SERIES
            .iter()
            .enumerate()
            .map(|(i, (_, _, prose))| {
                let total: u64 = self.days.iter().map(|d| d.series()[i]).sum();
                format!("{prose} {}", Count(total).grouped())
            })
            .collect();
        let rows: Vec<String> = self
            .days
            .iter()
            .map(|d| {
                let values: Vec<String> = d.series().iter().map(|v| Count(*v).grouped()).collect();
                format!("{} {}", d.date.strftime("%m/%d"), values.join(" "))
            })
            .collect();
        let unit_text = if unit.fract() == 0.0 {
            Count(unit as u64).grouped()
        } else {
            unit.to_string()
        };
        format!(
            "<title>Daily tokens, {} to {}{}: {}</title><desc>One column per day, stacked bottom to top: \
             Claude Code, Codex, Gemini. One block is {unit_text} tokens; a tool with any usage that day shows at least one block; \
             today ({}) is still counting. \
             Per day: {}.</desc>",
            first,
            last,
            if self.sample { " (sample data)" } else { "" },
            totals.join(", "),
            last.strftime("%m/%d"),
            rows.join("; ")
        )
    }
}

fn month_day(d: Date) -> String {
    d.strftime("%b %d").to_string().to_uppercase()
}

/// A clean amount: 1, 2, 2.5 or 5 times a power of ten.
fn nice(x: f64) -> bool {
    if x <= 0.0 {
        return false;
    }
    let e = x.log10().floor() as i32;
    let m = (x / 10f64.powi(e) * 1e6).round_ties_even() / 1e6;
    [1.0, 2.0, 2.5, 5.0, 10.0].contains(&m)
}

/// Gridline step in whole rows: a clean amount, 2 to 5 gridlines.
fn tick_rows(unit: f64) -> Option<i64> {
    (1..=GRID_ROWS)
        .find(|&k| nice((k * PER_ROW) as f64 * unit) && (2..=5).contains(&(GRID_ROWS / k)))
}

/// Smallest clean amount per block that keeps the tallest day within `MAX_ROWS` and has clean ticks.
fn pick_unit(peak: f64) -> f64 {
    for e in 0..15 {
        for m in [1.0, 1.25, 2.0, 2.5, 4.0, 5.0] {
            let u = m * 10f64.powi(e);
            if peak / u <= (MAX_ROWS * PER_ROW) as f64 && tick_rows(u).is_some() {
                return u;
            }
        }
    }
    1e15
}

/// One style per axis: shared unit and decimals, unit one blank apart.
fn axis_labels(values: &[f64]) -> Vec<String> {
    let top = values.iter().copied().fold(0.0, f64::max);
    let (div, suffix) = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")]
        .into_iter()
        .find(|(d, _)| top >= *d)
        .unwrap_or((1.0, ""));
    let decimals = (0..=2)
        .find(|&d| {
            values.iter().all(|v| {
                let scaled = v / div * 10f64.powi(d);
                (scaled - scaled.round_ties_even()).abs() < 1e-6
            })
        })
        .unwrap_or(2) as usize;
    values
        .iter()
        .map(|&v| {
            if v == 0.0 {
                "0".to_owned()
            } else {
                format!("{:.*} {suffix}", decimals, v / div)
                    .trim()
                    .to_owned()
            }
        })
        .collect()
}

/// Rounds the day's total to whole blocks, then gives blocks to tools by largest remainder.
/// A tool with any usage that day gets at least one block, so it never reads as unused: the
/// block comes from the tool with the most blocks when it has two or more, so the column keeps
/// the day's height, and is added on top otherwise.
fn split_blocks(values: [u64; 3], unit: f64) -> [u64; 3] {
    let sum: u64 = values.iter().sum();
    let total = ((sum as f64 / unit).round_ties_even() as u64).max(u64::from(sum > 0));
    let quotas = values.map(|v| v as f64 / unit);
    let mut rows = quotas.map(|q| q as u64);
    let left = total.saturating_sub(rows.iter().sum());
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| {
        let (ra, rb) = (quotas[a] - rows[a] as f64, quotas[b] - rows[b] as f64);
        rb.total_cmp(&ra)
    });
    for &i in order.iter().take(left as usize) {
        rows[i] += 1;
    }
    for i in 0..rows.len() {
        if values[i] == 0 || rows[i] > 0 {
            continue;
        }
        let most = (0..rows.len()).fold(0, |m, j| if rows[j] > rows[m] { j } else { m });
        if rows[most] >= 2 {
            rows[most] -= 1;
        }
        rows[i] = 1;
    }
    rows
}

/// First index of the largest value.
fn peak_index(totals: &[u64]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, &t) in totals.iter().enumerate() {
        if best.is_none_or(|b| t > totals[b]) {
            best = Some(i);
        }
    }
    best
}

fn col_rows(blocks: [u64; 3]) -> i64 {
    (blocks.iter().sum::<u64>() as i64 + PER_ROW - 1) / PER_ROW
}

fn block_xy(x: i64, j: i64) -> (i64, i64) {
    (
        x + (j % PER_ROW) * (BLK + GAP),
        BASE - ROW * (j / PER_ROW) - BLK,
    )
}

fn rects_path(rects: &[(i64, i64)]) -> String {
    rects
        .iter()
        .map(|(x, y)| format!("M{x} {y}h{BLK}v{BLK}h-{BLK}z"))
        .collect()
}

/// One day's stack, tools in stack order, on a surface-coloured backing that hides gridlines.
fn column(theme: &Theme, x: i64, blocks: [u64; 3], blink_top: bool) -> String {
    let total: u64 = blocks.iter().sum();
    if total == 0 {
        return String::new();
    }
    let mut by: Vec<(&str, Vec<(i64, i64)>)> = Vec::new();
    let mut j: u64 = 0;
    for ((key, _, _), &count) in SERIES.iter().zip(&blocks) {
        for _ in 0..count {
            if !(blink_top && j == total - 1) {
                let xy = block_xy(x, j as i64);
                match by.iter_mut().find(|(k, _)| k == key) {
                    Some((_, rects)) => rects.push(xy),
                    None => by.push((key, vec![xy])),
                }
            }
            j += 1;
        }
    }
    let h = ROW * col_rows(blocks) - GAP;
    let mut out = format!(
        r#"<rect x="{x}" y="{}" width="{COL}" height="{h}" {}/>"#,
        BASE - h,
        theme.paint("bg")
    );
    for (key, rects) in &by {
        out += &format!(r#"<path {} d="{}"/>"#, theme.paint(key), rects_path(rects));
    }
    if blink_top && let Some(i) = (0..blocks.len()).rev().find(|&i| blocks[i] > 0) {
        let top = block_xy(x, total as i64 - 1);
        out += &format!(
            r#"<g class="blink"><path {} d="{}"/></g>"#,
            theme.paint(SERIES[i].0),
            rects_path(&[top])
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_is_the_first_of_equal_maxima() {
        assert_eq!(peak_index(&[3, 9, 2, 9]), Some(1));
        assert_eq!(peak_index(&[0, 0]), Some(0));
        assert_eq!(peak_index(&[]), None);
    }

    #[test]
    fn largest_remainder_keeps_stack_order_on_ties() {
        // 1.5 + 1.5 + 0 = 3 blocks; equal remainders: the earlier tool gets the extra block.
        assert_eq!(split_blocks([15, 15, 0], 10.0), [2, 1, 0]);
        // halves round to even: 2.5 -> 2
        assert_eq!(split_blocks([25, 0, 0], 10.0), [2, 0, 0]);
        assert_eq!(split_blocks([0, 0, 0], 10.0), [0, 0, 0]);
    }

    #[test]
    fn every_tool_used_that_day_shows_a_block() {
        // a sliver beside a tall stack takes its block from the stack: the height stays 18
        assert_eq!(split_blocks([181, 1, 0], 10.0), [17, 1, 0]);
        // three slivers: one block each, on top of the single block of the day
        assert_eq!(split_blocks([4, 4, 4], 10.0), [1, 1, 1]);
        assert_eq!(split_blocks([1, 3, 0], 10.0), [1, 1, 0]);
    }
}
