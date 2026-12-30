use super::*;
use ring::Slice;
use ultron_core::{UsageKind, UsageReport};

fn share(value: f64, total: f64) -> String {
    let pct = 100. * value / total;
    if value == 0. {
        "0%".into()
    } else if pct < 0.05 {
        "<0.1%".into()
    } else if pct > 99.95 && value < total {
        ">99.9%".into()
    } else {
        format!("{pct:.1}%")
    }
}

fn short(n: u64) -> String {
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if n >= unit {
            return format!("{:.1}{suffix}", n as f64 / unit as f64);
        }
    }
    count(n)
}

pub(super) struct Distribution {
    title: &'static str,
    center: String,
    caption: &'static str,
    parts: Vec<Slice>,
}

impl Distribution {
    fn mix(total: &ModelUsage, colors: [Color; 4]) -> Self {
        let parts = token_parts(total)
            .into_iter()
            .zip([colors[3], colors[0], colors[1], colors[2]])
            .map(|((label, n), color)| Slice {
                label,
                amount: count(n),
                value: n as f64,
                color,
            })
            .collect();
        Self {
            title: "Token mix",
            center: short(total.tokens()),
            caption: "tokens",
            parts,
        }
    }
    fn tasks(a: &App, total: &ModelUsage, colors: [Color; 4]) -> Option<Self> {
        let metric = a.usage_metric;
        let mut grouped = UsageReport::default();
        for row in &a.usage.rows {
            grouped.record(ModelUsage {
                model: String::new(),
                ..row.clone()
            });
        }
        if grouped.rows.iter().filter(|r| metric.value(r) > 0.).count() < 2 {
            return None;
        }
        grouped
            .rows
            .sort_by(|a, b| metric.value(b).total_cmp(&metric.value(a)));
        let parts = grouped
            .rows
            .iter()
            .map(|r| Slice {
                label: cost::role(r.kind),
                amount: metric.label(r),
                value: metric.value(r),
                color: colors[match r.kind {
                    UsageKind::Chat => 0,
                    UsageKind::Compaction => 1,
                    UsageKind::Subagent => 2,
                    UsageKind::SubagentCompaction => 3,
                }],
            })
            .collect();
        let (title, center, caption) = match metric {
            Metric::Cost => (
                "Cost by task",
                if total.estimated_usd < 0.01 {
                    cost::price(total)
                } else {
                    format!("${:.2}", total.estimated_usd)
                },
                if total.incomplete() {
                    "partial"
                } else {
                    "estimate"
                },
            ),
            Metric::Tokens => ("Tokens by task", short(total.tokens()), "tokens"),
            Metric::Requests => ("Requests by task", short(total.requests), "requests"),
        };
        Some(Self {
            title,
            center,
            caption,
            parts,
        })
    }

    fn legend(&self, width: usize, stride: usize, p: &Palette) -> Vec<Line<'static>> {
        let total = self.parts.iter().map(|x| x.value).sum();
        let mut lines = Vec::new();
        for part in &self.parts {
            if !lines.is_empty() {
                lines.extend((1..stride).map(|_| Line::default()));
            }
            let label = Line::from(vec![
                Span::styled("■  ", if part.value > 0. { part.color } else { LINE }),
                Span::styled(part.label, p.fg),
            ]);
            let mut amount = Line::from(Span::styled(part.amount.clone(), p.fg).bold());
            if part.amount != "unpriced" && part.amount != "unreported" {
                amount.push_span(Span::styled(
                    format!("{:>9}", share(part.value, total)),
                    p.sub,
                ));
            }
            if label.width() + amount.width() < width {
                lines.push(pair(label, amount, width));
            } else {
                lines.push(label);
                lines.push(pair(Line::default(), amount, width));
            }
        }
        lines
    }

    fn draw(&self, chart: &Chart, aspect: f64, height: usize, aside: Line<'static>) -> Formatted {
        let mut block = Formatted::default();
        let w = chart.w;
        let title = chart.heading(self.title);
        if title.width() + aside.width() + 2 <= w {
            block.push(pair(title, aside, w));
        } else {
            block.push(title);
        }
        block.push(Line::default());
        let side = w >= 72;
        let max_width = if side {
            w.saturating_sub(48).min(w * 46 / 100)
        } else {
            w - 2
        };
        let h = height
            .min((max_width as f64 / aspect).floor() as usize)
            .max(7);
        let diameter = ((h as f64 * aspect).round() as usize).min(max_width);
        let ring = ring::render(
            diameter,
            h,
            &self.parts,
            &self.center,
            self.caption,
            chart.p,
        );
        let mut area = Formatted::default();
        if side {
            let inset = (w / 2).saturating_sub(diameter + 3) / 2;
            let start = (w / 2 + 2).min(w - 42);
            let stride = if h >= 14 { 3 } else { 2 };
            let mut labels = self.legend(w - start, stride, chart.p);
            if labels.len() > h {
                labels = self.legend(w - start, 1, chart.p);
            }
            let pad = h.saturating_sub(labels.len()) / 2;
            for (i, row) in ring.into_iter().enumerate() {
                let mut line = Line::from(gap(inset));
                line.spans.extend(row.spans);
                if let Some(item) = i.checked_sub(pad).and_then(|n| labels.get(n)) {
                    line.push_span(gap(start.saturating_sub(line.width())));
                    line.spans.extend(item.spans.clone());
                }
                area.push(line);
            }
            area.omit_gutter(start as u16);
        } else {
            for row in ring {
                let mut line = Line::from(gap((w - diameter) / 2));
                line.spans.extend(row.spans);
                area.push(line);
            }
            area.omit_gutter(w as u16);
            area.push(Line::default());
            for line in self.legend(w, 1, chart.p) {
                area.push(line);
            }
        }
        block.extend(area);
        block
    }
}

impl Chart<'_> {
    // Use the chosen accent first and avoid assigning nearly the same color
    // to a second category when the user picks a different theme.
    fn colors(&self) -> [Color; 4] {
        let mut colors = [self.accent; 4];
        let mut i = 1;
        for candidate in [
            Color::Rgb(165, 146, 243),
            Color::Rgb(242, 183, 107),
            Color::Rgb(104, 194, 152),
            Color::Rgb(110, 165, 241),
        ] {
            if let (Color::Rgb(r, g, b), Color::Rgb(a, c, d)) = (self.accent, candidate)
                && r.abs_diff(a) as u16 + g.abs_diff(c) as u16 + (b.abs_diff(d) as u16) < 115
            {
                continue;
            }
            colors[i] = candidate;
            i += 1;
            if i == 4 {
                break;
            }
        }
        colors
    }

    pub(super) fn overview(&self, a: &App, total: &ModelUsage, budget: usize) -> Option<Formatted> {
        if self.w < 32 || total.tokens() == 0 {
            return None;
        }
        let side = self.w >= 72;
        let extra = if side { 2 } else { 9 };
        if budget < extra + 9 {
            return None;
        }
        let colors = self.colors();
        let tasks = (budget >= 2 * (extra + 10) + 2)
            .then(|| Distribution::tasks(a, total, colors))
            .flatten();
        let slots = 1 + usize::from(tasks.is_some());
        let height = ((budget + 2) / slots)
            .saturating_sub(extra + 2)
            .clamp(9, 22);
        let mut out = Distribution::mix(total, colors).draw(
            self,
            a.cell_aspect,
            height,
            Line::from(format!(
                "{} input   ·   {} output",
                count(total.input),
                count(total.output)
            ))
            .fg(self.p.sub),
        );
        if let Some(tasks) = tasks {
            out.push(Line::default());
            out.push(Line::default());
            let basis = if a.usage_metric == Metric::Cost && total.incomplete() {
                "Share of priced usage"
            } else {
                "Share of conversation"
            };
            out.extend(tasks.draw(
                self,
                a.cell_aspect,
                height,
                Line::from(basis).fg(self.p.sub),
            ));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_categories_stay_visible_without_overstating_their_share() {
        assert_eq!(share(0., 10.), "0%");
        assert_eq!(share(1940., 89223180.), "<0.1%");
        assert_eq!(share(75125992., 89223180.), "84.2%");
        assert_eq!(share(99999., 100000.), ">99.9%");
    }
}
