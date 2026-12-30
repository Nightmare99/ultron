//! The upper and lower half of each character cell are separate pixels.
//! Sample their coverage to keep circular edges smooth even on small screens.
use super::*;
use std::f64::consts::TAU;

pub(super) struct Slice {
    pub label: &'static str,
    pub amount: String,
    pub value: f64,
    pub color: Color,
}

fn pixel(x: usize, y: usize, w: usize, h: usize, stops: &[(f64, Color)]) -> Color {
    let mut sum = [0_u32; 3];
    const GRID: u32 = 3;
    for i in 0..GRID {
        let u = 2. * (x as f64 + (i as f64 + 0.5) / GRID as f64) / w as f64 - 1.;
        for j in 0..GRID {
            let v = (y as f64 + (j as f64 + 0.5) / GRID as f64) / h as f64 - 1.;
            if !(0.58_f64.powi(2)..=1.).contains(&(u * u + v * v)) {
                continue;
            }
            let angle = u.atan2(-v).rem_euclid(TAU) / TAU;
            if let Some((_, Color::Rgb(r, g, b))) = stops.iter().find(|(end, _)| angle < *end) {
                sum[0] += *r as u32;
                sum[1] += *g as u32;
                sum[2] += *b as u32;
            }
        }
    }
    let [r, g, b] = sum.map(|v| (v / (GRID * GRID)) as u8);
    Color::Rgb(r, g, b)
}

/// Reserve a true zero for empty categories and leave the actual values in
/// the adjacent legend even when a slice is smaller than a terminal pixel.
pub(super) fn render(
    w: usize,
    h: usize,
    data: &[Slice],
    value: &str,
    caption: &str,
    p: &Palette,
) -> Vec<Line<'static>> {
    let total: f64 = data.iter().map(|x| x.value).sum();
    let mut acc = 0.;
    let mut stops: Vec<_> = data
        .iter()
        .filter(|x| x.value > 0.)
        .map(|x| {
            acc += x.value;
            (acc / total, x.color)
        })
        .collect();
    if let Some(last) = stops.last_mut() {
        last.0 = 1.;
    }
    let mut rows = Vec::with_capacity(h);
    for y in 0..h {
        let mut line = Line::default();
        let label = if y == h / 2 - 1 {
            Some((value, Style::new().fg(p.fg).bold()))
        } else if y == h / 2 {
            Some((caption, Style::new().fg(p.sub)))
        } else {
            None
        };
        let label = label.filter(|(s, _)| !s.is_empty() && s.width() <= w / 2);
        let mut x = 0;
        while x < w {
            if let Some((text, style)) = label
                && x == (w - text.width()) / 2
            {
                line.push_span(Span::styled(text.to_owned(), style));
                x += text.width();
                continue;
            }
            let hi = pixel(x, 2 * y, w, h, &stops);
            let lo = pixel(x, 2 * y + 1, w, h, &stops);
            let (glyph, style) = if hi == BG && lo == BG {
                (" ", Style::new())
            } else {
                ("▀", Style::new().fg(hi).bg(lo))
            };
            if let Some(last) = line.spans.last_mut()
                && last.style == style
            {
                last.content.to_mut().push_str(glyph);
            } else {
                line.push_span(Span::styled(glyph, style));
            }
            x += 1;
        }
        rows.push(line);
    }
    rows
}
