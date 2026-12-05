use std::collections::HashMap;

/// A sparse pixel grid emitted as one `<path>` per paint, horizontal runs merged.
#[derive(Debug, Default, Clone)]
pub struct Canvas {
    pixels: Vec<((i64, i64), String)>,
    index: HashMap<(i64, i64), usize>,
}

impl Canvas {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a pixel; repainting keeps its original position in drawing order.
    pub fn set(&mut self, x: i64, y: i64, paint: &str) {
        match self.index.get(&(x, y)) {
            Some(&i) => paint.clone_into(&mut self.pixels[i].1),
            None => {
                self.index.insert((x, y), self.pixels.len());
                self.pixels.push(((x, y), paint.to_owned()));
            }
        }
    }

    /// Paints in order of first use; within a paint, rows top to bottom. `paint` is the fill
    /// attribute, e.g. `class="tk-frame"`.
    pub fn svg(&self) -> String {
        let mut order: Vec<&str> = Vec::new();
        let mut by_paint: HashMap<&str, Vec<(i64, i64)>> = HashMap::new();
        for ((x, y), paint) in &self.pixels {
            by_paint
                .entry(paint)
                .or_insert_with(|| {
                    order.push(paint);
                    Vec::new()
                })
                .push((*y, *x));
        }
        let mut out = String::new();
        for paint in order {
            let mut pts = by_paint.remove(paint).unwrap_or_default();
            pts.sort_unstable();
            let mut d = String::new();
            let mut i = 0;
            while i < pts.len() {
                let (y, x) = pts[i];
                let mut j = i;
                while j + 1 < pts.len() && pts[j + 1] == (y, pts[j].1 + 1) {
                    j += 1;
                }
                let w = j - i + 1;
                d.push_str(&format!("M{x} {y}h{w}v1h-{w}z"));
                i = j + 1;
            }
            out.push_str(&format!(r#"<path {paint} d="{d}"/>"#));
        }
        out
    }
}
