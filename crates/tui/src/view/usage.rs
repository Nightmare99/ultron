//! Full-screen conversation totals and directly labelled comparisons.
//! The ledger records aggregates, so the graphs compare categories over
//! the same conversation, without inventing a time series.
mod charts;
mod ring;
use super::*;
use crate::cost;
use ultron_core::ModelUsage;

// PTYs and multiplexers sometimes report only rows and columns.
pub(crate) fn cell_aspect() -> f64 {
    if let Ok(size) = crossterm::terminal::window_size() {
        let ratio =
            (size.height as f64 * size.columns as f64) / (size.width as f64 * size.rows as f64);
        if (1.2..=3.0).contains(&ratio) {
            return ratio;
        }
    }
    2.
}

fn token_parts(t: &ModelUsage) -> [(&'static str, u64); 4] {
    let read = t.cache_read.min(t.input);
    let written = t.cache_written.min(t.input - read);
    [
        ("Fresh input", t.input - read - written),
        ("Cache reads", read),
        ("Cache writes", written),
        ("Output", t.output),
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Metric {
    #[default]
    Cost,
    Tokens,
    Requests,
}

impl Metric {
    const ALL: [Self; 3] = [Self::Cost, Self::Tokens, Self::Requests];

    pub fn initial(total: &ModelUsage) -> Self {
        if total.has_estimate() || total.requests == 0 {
            Self::Cost
        } else if total.tokens() > 0 {
            Self::Tokens
        } else {
            Self::Requests
        }
    }
    pub fn cycle(&mut self, reverse: bool) {
        *self = Self::ALL[(*self as usize + if reverse { 2 } else { 1 }) % 3];
    }
    fn name(self) -> &'static str {
        match self {
            Self::Cost => "Cost",
            Self::Tokens => "Tokens",
            Self::Requests => "Requests",
        }
    }
    fn value(self, row: &ModelUsage) -> f64 {
        match self {
            Self::Cost => row.estimated_usd,
            Self::Tokens => row.tokens() as f64,
            Self::Requests => row.requests as f64,
        }
    }
    fn label(self, row: &ModelUsage) -> String {
        match self {
            Self::Cost => cost::price(row),
            Self::Tokens => count(row.tokens()),
            Self::Requests => count(row.requests),
        }
    }
}

fn count(n: u64) -> String {
    let mut digits = n.to_string();
    for i in (1..digits.len()).rev().skip(2).step_by(3) {
        digits.insert(i, ',');
    }
    digits
}

fn gap(width: usize) -> Span<'static> {
    Span::raw(" ".repeat(width))
}

fn pair(mut left: Line<'static>, right: Line<'static>, width: usize) -> Line<'static> {
    left.push_span(gap(width.saturating_sub(left.width() + right.width())));
    left.spans.extend(right.spans.into_iter().map(|s| {
        let style = right.style.patch(s.style);
        s.style(style)
    }));
    left
}

// Keep every bar on a zero baseline. Sub-cell precision leaves room for
// small contributions without exaggerating zero or missing values.
fn bar(line: &mut Line<'static>, width: usize, ratio: f64, ink: Color) {
    let eighths = (width as f64 * 8.0 * ratio.clamp(0., 1.)).round() as usize;
    let mut filled = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        filled.push([' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'][eighths % 8]);
    }
    line.push_span(Span::styled(filled, ink));
    line.push_span(Span::styled("─".repeat(width - eighths.div_ceil(8)), LINE));
}

struct Chart<'a> {
    w: usize,
    accent: Color,
    p: &'a Palette,
}

impl Chart<'_> {
    fn heading(&self, text: &'static str) -> Line<'static> {
        Line::from(Span::styled(text, self.p.fg).bold())
    }

    fn totals(&self, out: &mut Formatted, t: &ModelUsage) {
        let w = self.w;
        let rate = if t.input == 0 {
            "—".to_string()
        } else {
            format!(
                "{:.1}%",
                t.cache_read.min(t.input) as f64 * 100. / t.input as f64
            )
        };
        let price = if t.requests == 0 {
            "—".to_string()
        } else {
            cost::price(t)
        };
        let metrics = [
            ("Estimated cost", price),
            ("Total tokens", count(t.tokens())),
            ("Requests", count(t.requests)),
            ("Cached input", rate),
        ];
        let cols = if w >= 72 {
            4
        } else if w >= 40 {
            2
        } else {
            1
        };
        let cell = w / cols;
        for group in metrics.chunks(cols) {
            if cols == 1 || group.iter().any(|(_, v)| v.width() + 1 >= cell) {
                for (label, value) in group {
                    let left = Line::from(Span::styled(*label, self.p.sub));
                    let right = Line::from(Span::styled(value.clone(), self.accent).bold());
                    if left.width() + right.width() < w {
                        out.push(pair(left, right, w));
                    } else {
                        out.push(left);
                        out.wrap(right, w);
                    }
                }
            } else {
                let mut names = Line::default();
                let mut values = Line::default();
                for (i, (label, value)) in group.iter().enumerate() {
                    names.push_span(gap(i * cell - names.width()));
                    values.push_span(gap(i * cell - values.width()));
                    names.push_span(Span::styled(*label, self.p.sub));
                    values.push_span(
                        Span::styled(
                            value.clone(),
                            if *label == "Estimated cost" {
                                self.accent
                            } else {
                                self.p.fg
                            },
                        )
                        .bold(),
                    );
                }
                out.push(names);
                out.push(values);
            }
        }
        if t.requests == 0 {
            out.wrap(
                Line::from("No requests tracked in this conversation yet.").fg(self.p.sub),
                w,
            );
        }
        if t.unpriced_tokens > 0 {
            let unit = if t.unpriced_tokens == 1 {
                "token has"
            } else {
                "tokens have"
            };
            out.wrap(
                Line::from(format!(
                    "{} {unit} no price. Set USD per million tokens in F7 → e.",
                    count(t.unpriced_tokens)
                ))
                .fg(self.p.sub),
                w,
            );
        }
        if t.unreported_requests > 0 {
            out.wrap(
                Line::from(format!(
                    "Requests without token counts   {}",
                    count(t.unreported_requests)
                ))
                .fg(self.p.sub),
                w,
            );
        }
    }

    fn mix(&self, t: &ModelUsage, w: usize) -> Formatted {
        let mut out = Formatted::default();
        let parts = token_parts(t);
        let most = parts.iter().map(|x| x.1).max().unwrap_or(0);
        let digits = count(most).len();
        let title = self.heading("Token mix");
        let input = Line::from(format!("{} input", count(t.input))).fg(self.p.sub);
        if title.width() + input.width() + 2 <= w {
            out.push(pair(title, input, w));
        } else {
            out.push(title);
            out.wrap(input, w);
        }
        for (label, n) in parts {
            let mut line = Line::from(Span::styled(format!("{label:<13}"), self.p.sub));
            let amount = Line::from(count(n)).fg(self.p.fg);
            if w >= 18 + digits {
                bar(
                    &mut line,
                    w - 15 - digits,
                    n as f64 / t.tokens().max(1) as f64,
                    if n == most { self.accent } else { self.p.sub },
                );
            }
            out.wrap(pair(line, amount, w), w);
        }
        out
    }

    fn context(&self, a: &App, w: usize) -> Formatted {
        let c = a.context;
        let mut out = Formatted::default();
        let free = c.remaining_percent();
        let title = self.heading("Current context");
        let percent = Line::from(format!("{free}% free")).fg(self.accent);
        if w > title.width() + percent.width() {
            out.push(pair(title, percent, w));
        } else {
            out.push(title);
            out.push(percent);
        }
        let units = if c.history_bytes {
            "history bytes"
        } else if c.estimated {
            "estimated tokens"
        } else {
            "tokens"
        };
        out.wrap(
            Line::from(format!("{} / {} {units}", count(c.used), count(c.capacity))).fg(self.p.sub),
            w,
        );
        let used = ((c.used as f64 / c.capacity.max(1) as f64).min(1.) * w as f64).round() as usize;
        let mark = (w * c.compact_percent as usize / 100).min(w - 1);
        let mut line = Line::default();
        for (start, end) in [(0, mark), (mark + 1, w)] {
            let fill = used.clamp(start, end) - start;
            line.push_span(Span::styled("━".repeat(fill), self.accent));
            line.push_span(Span::styled("─".repeat(end - start - fill), LINE));
            if start == 0 {
                line.push_span(Span::styled("│", self.p.fg));
            }
        }
        out.push(line);
        let trigger = Line::from(format!("Compact at {}% used", c.compact_percent)).fg(self.p.sub);
        let threshold = (c.capacity as u128 * c.compact_percent as u128 / 100) as u64;
        let room = threshold.saturating_sub(c.used);
        let unit = if c.history_bytes { "bytes" } else { "tokens" };
        let left = Line::from(format!("{} {unit} until compaction", count(room))).fg(self.p.sub);
        if w >= trigger.width() + left.width() + 4 && c.capacity > 0 {
            out.push(pair(trigger, left, w));
        } else {
            out.wrap(trigger, w);
        }
        let worker = &a.b.settings.compaction_model;
        let model = if worker.is_empty() {
            "Follow chat model"
        } else {
            worker.as_str()
        };
        out.wrap(Line::from(format!("Summary   {model}")).fg(self.p.sub), w);
        if c.history_bytes && a.b.target().starts_with("copilot:") {
            out.wrap(
                Line::from("Run /refresh copilot to check model limits.").fg(self.p.sub),
                w,
            );
        }
        out
    }

    fn tabs(&self, metric: Metric) -> Line<'static> {
        let mut tabs = Line::default();
        for item in Metric::ALL {
            if !tabs.spans.is_empty() {
                tabs.push_span(gap(2));
            }
            let style = if metric == item {
                Style::default().fg(self.accent).bold().underlined()
            } else {
                Style::default().fg(self.p.sub)
            };
            tabs.push_span(Span::styled(item.name(), style));
        }
        tabs
    }

    fn breakdown(&self, out: &mut Formatted, a: &App, spacious: bool) {
        let w = self.w;
        let metric = a.usage_metric;
        let tabs = self.tabs(metric);
        let title = self.heading("By model and task");
        if title.width() + tabs.width() + 2 <= w {
            out.push(pair(title, tabs, w));
        } else {
            out.push(title);
            if tabs.width() <= w {
                out.push(tabs)
            } else {
                out.push(Line::from(metric.name()).fg(self.accent))
            }
        }
        if spacious {
            out.push(Line::default());
        }
        let mut rows: Vec<_> = a.usage.rows.iter().collect();
        rows.sort_by(|x, y| metric.value(y).total_cmp(&metric.value(x)));
        let peak = rows.first().map_or(0., |r| metric.value(r));
        let label_width = rows
            .iter()
            .map(|r| r.model.width() + 5 + cost::role(r.kind).width())
            .max()
            .unwrap_or(0);
        let digits = rows
            .iter()
            .map(|r| metric.label(r).width())
            .max()
            .unwrap_or(0);
        let stacked = spacious || label_width + digits + 20 > w;
        for (index, row) in rows.iter().enumerate() {
            let mut line = Line::from(vec![
                Span::styled(row.model.clone(), self.p.fg).bold(),
                Span::styled(format!("  ·  {}", cost::role(row.kind)), self.p.sub),
            ]);
            if stacked {
                out.wrap(line, w);
                line = Line::default();
            } else {
                line.push_span(gap(label_width + 3 - line.width()));
            }
            let value = metric.value(row);
            let ink = if index == 0 && peak > 0. {
                self.accent
            } else {
                self.p.sub
            };
            let available = w.saturating_sub(line.width() + digits + 2);
            if available > 2 {
                bar(
                    &mut line,
                    available,
                    if peak > 0. { value / peak } else { 0. },
                    ink,
                );
            }
            let amount =
                Line::from(metric.label(row)).fg(if index == 0 { self.accent } else { self.p.fg });
            out.wrap(pair(line, amount, w), w);
            let mut detail = Vec::new();
            if metric != Metric::Cost {
                detail.push(cost::price(row));
            }
            if metric != Metric::Requests {
                let unit = if row.requests == 1 {
                    "request"
                } else {
                    "requests"
                };
                detail.push(format!("{} {unit}", count(row.requests)));
            }
            detail.push(format!("{} in", count(row.input)));
            detail.push(format!("{} out", count(row.output)));
            if row.cache_read > 0 {
                detail.push(format!("{} cached", count(row.cache_read)));
            }
            if row.cache_written > 0 {
                detail.push(format!("{} written", count(row.cache_written)));
            }
            // Wrap between fields so counts never drift onto a separate row.
            let mut fields = String::new();
            let separator = if w >= 70 { "  ·  " } else { " · " };
            for field in detail {
                if !fields.is_empty() {
                    if fields.width() + separator.width() + field.width() > w {
                        out.wrap(Line::from(std::mem::take(&mut fields)).fg(self.p.sub), w);
                    } else {
                        fields.push_str(separator);
                    }
                }
                fields.push_str(&field);
            }
            out.wrap(Line::from(fields).fg(self.p.sub), w);
            if index + 1 < rows.len() {
                out.push(Line::default());
            }
        }
    }
}

pub(super) fn render(f: &mut Frame, a: &mut App, accent: Color, p: &Palette) {
    let full = content_bounds(f.area());
    let width = full.width;
    let w = width as usize;
    let chart = Chart { w, accent, p };
    let total = a.usage.total();
    let top = if full.height >= 16 { 2 } else { 1 };
    let cap = (full.height - top - 1) as usize;
    let mut body = Formatted::default();
    chart.totals(&mut body, &total);
    body.push(Line::default());
    let mut details = Formatted::default();
    if total.requests > 0 {
        chart.breakdown(&mut details, a, cap >= 48 && w >= 48);
    } else {
        details.wrap(
            Line::from(
                "Set token prices with F7 → e. Usage appears here after the first response.",
            )
            .fg(p.sub),
            w,
        );
    }
    let context = chart.context(a, w);
    let reserved = body.len() + context.len() + 5 + details.len();
    // With a long, already-scrollable list, keep room for an overview.
    let budget = cap
        .saturating_sub(reserved)
        .max(if cap >= 48 { cap / 3 } else { 0 });
    if let Some(charts) = chart.overview(a, &total, budget) {
        let spare = budget.saturating_sub(charts.len());
        let pad = (spare / 4).min(4);
        for _ in 0..pad {
            body.push(Line::default());
        }
        body.extend(context);
        for _ in 0..2 + pad {
            body.push(Line::default());
        }
        body.extend(charts);
        for _ in 0..2 + pad {
            body.push(Line::default());
        }
    } else {
        if w >= 74 && total.tokens() > 0 {
            let left_width = (w - 6) / 2;
            let mix = chart.mix(&total, left_width);
            let context = chart.context(a, w - left_width - 6);
            for i in 0..mix.len().max(context.len()) {
                let mut line = mix.get(i).cloned().unwrap_or_default();
                line.push_span(gap((left_width + 6).saturating_sub(line.width())));
                if let Some(other) = context.get(i) {
                    line.spans.extend(other.spans.clone());
                }
                body.push(line);
            }
        } else {
            if total.tokens() > 0 {
                body.extend(chart.mix(&total, w));
                body.push(Line::default());
            }
            body.extend(chart.context(a, w));
        }
        body.push(Line::default());
    }
    body.extend(details);
    let max = body.len().saturating_sub(cap);
    a.scroll = a.scroll.min(max);
    let pos = if max > 0 {
        format!("{}–{} / {}", a.scroll + 1, a.scroll + cap, body.len())
    } else {
        String::new()
    };
    let mut header = Line::from(Span::styled("Usage", accent).bold());
    if w > pos.len() + 12 {
        header.push_span(Span::styled(
            format!(
                "   {}",
                elide(&a.title, width.saturating_sub(10 + pos.len() as u16))
            ),
            p.sub,
        ));
    }
    let x = full.x;
    f.render_widget(
        pair(header, Line::from(pos).fg(p.sub), w),
        Rect::new(x, full.y, width, 1),
    );
    for (y, (idx, line)) in body.iter().enumerate().skip(a.scroll).take(cap).enumerate() {
        let y = full.y + top + y as u16;
        a.copy[y as usize] = Some(body.copy_row(idx, x, width));
        f.render_widget(line, Rect::new(x, y, width, 1));
    }
    let hint = if total.requests == 0 {
        shortcuts(
            width,
            &[
                "F7  Model prices     F10  Account limits     Esc  Back",
                "F7 Prices   F10 Limits   Esc Back",
                "F7 Prices   Esc Back",
            ],
        )
    } else {
        shortcuts(
            width,
            &[
                "Tab  Change metric     ↑↓  Scroll     F7  Prices     F10  Account limits     Esc  Back",
                "Tab Metric   ↑↓ Scroll   F7 Prices   F10 Limits   Esc Back",
                "Tab Metric   ↑↓ Scroll   Esc Back",
                "Tab Metric  ↑↓ Esc",
            ],
        )
    };
    draw(f, x, full.bottom() - 1, width, hint, p.sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_share_a_true_zero_and_total_width() {
        for (fraction, shape) in [(0., "────"), (0.125, "▌───"), (0.5, "██──"), (1., "████")]
        {
            let mut line = Line::default();
            bar(&mut line, 4, fraction, CYAN);
            assert_eq!(line.to_string(), shape);
        }
    }

    #[test]
    fn input_cache_categories_do_not_double_count_tokens() {
        let palette = Palette::new(&Default::default());
        let chart = Chart {
            w: 80,
            accent: CYAN,
            p: &palette,
        };
        let row = ModelUsage {
            requests: 1,
            input: 10000,
            cache_read: 3500,
            cache_written: 1500,
            output: 400,
            unpriced_tokens: 10400,
            ..Default::default()
        };
        assert_eq!(Metric::initial(&row), Metric::Tokens);
        let mix = chart.mix(&row, 44);
        for (line, expected) in mix
            .iter()
            .zip(["10,000 input", "5,000", "3,500", "1,500", "400"])
        {
            assert!(line.to_string().ends_with(expected));
            assert_eq!(line.width(), 44);
        }
        assert_eq!(
            Metric::initial(&ModelUsage {
                requests: 1,
                unreported_requests: 1,
                ..Default::default()
            }),
            Metric::Requests
        );
    }
}
