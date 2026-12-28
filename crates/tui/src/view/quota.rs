//! Account allowances are separate from the conversation token ledger.
use super::*;
use crossterm::event::KeyCode as K;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::task::JoinSet;
use ultron_core::{AccountQuota, Backend, QuotaLimit, Store};

const REFRESH: Duration = Duration::from_secs(60);
const REVEAL: Duration = Duration::from_millis(350);
const AMBER: Color = Color::Rgb(235, 188, 101);

#[derive(Default)]
struct Account {
    id: &'static str,
    title: &'static str,
    active: bool,
    data: Option<AccountQuota>,
    received: Option<Instant>,
    first_reading: Option<Instant>,
    error: Option<String>,
}

pub(crate) struct Dashboard {
    accounts: Vec<Account>,
    jobs: JoinSet<(usize, anyhow::Result<AccountQuota>)>,
    requested: Instant,
    tick: Instant,
    offset: usize,
    page: usize,
}

impl Dashboard {
    pub(crate) fn open(b: &Backend) -> Self {
        let mut accounts = vec![];
        for (id, title) in [
            ("chatgpt", "ChatGPT"),
            ("copilot", "GitHub Copilot"),
            ("antigravity", "Antigravity"),
        ] {
            if crate::config::connected(b, id) {
                accounts.push(Account {
                    id,
                    title,
                    active: b.target().split_once(':').is_some_and(|(p, _)| p == id),
                    ..Default::default()
                });
            }
        }
        accounts.sort_by_key(|a| !a.active);
        let mut view = Self {
            accounts,
            jobs: JoinSet::new(),
            requested: Instant::now(),
            tick: Instant::now(),
            offset: 0,
            page: 1,
        };
        view.refresh(&b.store);
        view
    }
    fn refresh(&mut self, store: &Store) {
        if !self.jobs.is_empty() {
            return;
        }
        self.requested = Instant::now();
        for (i, account) in self.accounts.iter().enumerate() {
            let store = store.clone();
            let id = account.id;
            self.jobs
                .spawn(async move { (i, store.account_quota(id).await) });
        }
    }
    pub(crate) fn poll(&mut self, store: &Store) -> bool {
        if self.accounts.is_empty() {
            return false;
        }
        let mut dirty = false;
        while let Some(result) = self.jobs.try_join_next() {
            dirty = true;
            if let Ok((index, result)) = result {
                let account = &mut self.accounts[index];
                match result {
                    Ok(data) => {
                        account.data = Some(data);
                        let at = Instant::now();
                        account.first_reading.get_or_insert(at);
                        account.received = Some(at);
                        account.error = None;
                    }
                    Err(e) => account.error = Some(e.to_string()),
                }
            }
        }
        if self.tick.elapsed() >= Duration::from_secs(10) {
            self.tick = Instant::now();
            dirty = true;
        }
        if self.requested.elapsed() >= REFRESH && self.jobs.is_empty() {
            self.refresh(store);
            dirty = true;
        }
        dirty
    }
    pub(crate) fn animating(&self) -> bool {
        !self.jobs.is_empty()
            || self
                .accounts
                .iter()
                .any(|a| a.first_reading.is_some_and(|at| at.elapsed() < REVEAL))
    }
    pub(crate) fn key(&mut self, key: K, store: &Store) {
        match key {
            K::Char('r' | 'R') => self.refresh(store),
            K::Up => self.offset = self.offset.saturating_sub(1),
            K::Down => self.offset = self.offset.saturating_add(1),
            K::PageUp => self.offset = self.offset.saturating_sub(self.page),
            K::PageDown => self.offset = self.offset.saturating_add(self.page),
            K::Home => self.offset = 0,
            K::End => self.offset = usize::MAX,
            _ => {}
        }
    }
}

fn countdown(reset: u64, now: u64) -> String {
    let minutes = reset.saturating_sub(now).div_ceil(60);
    match minutes {
        0 => "Reset due".into(),
        1..60 => format!("in {minutes}m"),
        60..1440 => format!("in {}h {:02}m", minutes / 60, minutes % 60),
        _ => format!("in {}d {}h", minutes / 1440, minutes % 1440 / 60),
    }
}

fn amount(n: f64) -> String {
    let mut s = format!("{n:.2}");
    if s.ends_with(".00") {
        s.truncate(s.len() - 3);
    }
    let digits = s.split('.').next().unwrap().len();
    for i in (1..digits).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

fn bar(width: usize, left: f64, reveal: f64, ink: Color) -> [Span<'static>; 2] {
    let full = (left * width as f64 / 100.).round() as usize;
    let cells = full.clamp(usize::from(left > 0.), width - usize::from(left < 100.));
    let bright = (cells as f64 * reveal).round() as usize;
    [
        Span::styled("━".repeat(bright), ink),
        Span::styled("─".repeat(width - bright), LINE),
    ]
}

fn draw_limit(
    rows: &mut Vec<Line<'static>>,
    q: &QuotaLimit,
    width: usize,
    now: u64,
    accent: Color,
    p: &Palette,
    reveal: f64,
) {
    let left = q.remaining_percent;
    let ink = match left {
        Some(n) if n <= 10. => p.red,
        Some(n) if n <= 25. => AMBER,
        _ => accent,
    };
    let value = if q.unlimited {
        "Unlimited".into()
    } else if let Some(n) = left {
        if n > 0. && n < 1. {
            "<1%".into()
        } else if n > 99. && n < 100. {
            ">99%".into()
        } else {
            format!("{n:.0}%")
        }
    } else if let Some(n) = q.remaining {
        amount(n)
    } else {
        "—".into()
    };
    let reset = q
        .resets_at
        .map(|time| countdown(time, now))
        .unwrap_or_default();
    let balance = if !q.unlimited && left.is_some() {
        q.remaining.map(|n| match q.total {
            Some(total) => format!("{} / {}", amount(n), amount(total)),
            None => format!("{} left", amount(n)),
        })
    } else {
        None
    };
    let wide = width >= 56;
    let inset = if wide { 3 } else { 0 };
    let label_width = if wide {
        29
    } else {
        width.saturating_sub(value.width() + 2).max(5)
    };
    // Keep the window name even when a model family takes two rows.
    let mut chunks = Vec::new();
    let label = if q.label.width() > label_width - inset {
        q.label
            .replace(" · 5 hours", " · 5h")
            .replace(" · Weekly", " · Week")
    } else {
        q.label.clone()
    };
    wrap(Line::from(label).fg(p.fg), label_width - inset, &mut chunks);
    let mut line = chunks.pop().unwrap_or_default();
    for mut chunk in chunks {
        chunk.spans.insert(0, Span::raw(" ".repeat(inset)));
        rows.push(chunk);
    }
    line.spans.insert(0, Span::raw(" ".repeat(inset)));
    line.push_span(" ".repeat(label_width.saturating_sub(line.width())));
    if wide {
        let meter = width - label_width - 20;
        if let Some(n) = left {
            line.spans.extend(bar(meter, n, reveal, ink));
        } else {
            line.push_span(" ".repeat(meter.saturating_sub(value.width().saturating_sub(7))));
        }
        line.push_span(Span::styled(format!("{value:>7}"), ink).bold());
        line.push_span(Span::styled(format!("{reset:>13}"), p.sub));
        rows.push(line);
    } else {
        line.push_span(Span::styled(format!("  {value}"), ink).bold());
        rows.push(line);
        let mut detail = Line::default();
        if let Some(n) = left {
            detail
                .spans
                .extend(bar(width.saturating_sub(12).max(4), n, reveal, ink));
        }
        if !reset.is_empty() {
            detail.push_span(Span::styled(format!("{reset:>12}"), p.sub));
        }
        if detail.width() > 0 {
            rows.push(detail);
        }
    }
    if let Some(balance) = balance {
        let padding = if wide { label_width } else { 0 };
        wrap(
            Line::from(format!("{}{balance}", " ".repeat(padding))).fg(p.sub),
            width,
            rows,
        );
    }
}

impl Dashboard {
    fn rows(
        &self,
        width: usize,
        accent: Color,
        p: &Palette,
        motion: bool,
        now: u64,
    ) -> Vec<Line<'static>> {
        let mut rows = vec![];
        if self.accounts.is_empty() {
            for (text, ink) in [
                ("No connected accounts", p.fg),
                (
                    "Connect ChatGPT, Copilot or Antigravity in Accounts to see your limits.",
                    p.sub,
                ),
                (
                    "API keys and local models have no subscription data here.",
                    p.sub,
                ),
            ] {
                wrap(Line::from(text).fg(ink), width, &mut rows);
                rows.push(Line::default());
            }
            rows.pop();
        }
        for account in &self.accounts {
            if !rows.is_empty() {
                rows.push(Line::default());
            }
            let mut heading = Line::from(vec![
                Span::styled(
                    if account.active { "●  " } else { "○  " },
                    if account.active { accent } else { p.sub },
                ),
                Span::styled(account.title, p.fg).bold(),
            ]);
            if let Some(plan) = account.data.as_ref().and_then(|d| d.plan.as_deref()) {
                let plan = plan.replace(['_', '-'], " ");
                let room = width.saturating_sub(heading.width() + 3);
                if room > 3 {
                    heading.push_span(Span::styled(
                        format!("   {}", elide(&plan, room as u16)),
                        p.sub,
                    ));
                }
            }
            rows.push(heading);
            if let Some(error) = &account.error {
                let text = if let Some(age) = account.received {
                    format!(
                        "Last reading {}m ago · {error}",
                        age.elapsed().as_secs().div_ceil(60)
                    )
                } else {
                    error.clone()
                };
                wrap(Line::from(text).fg(AMBER), width, &mut rows);
            }
            if let Some(data) = &account.data {
                let reveal = account.first_reading.filter(|_| motion).map_or(1., |at| {
                    let t = (at.elapsed().as_secs_f64() / REVEAL.as_secs_f64()).min(1.);
                    1. - (1. - t).powi(3)
                });
                for q in &data.limits {
                    draw_limit(&mut rows, q, width, now, accent, p, reveal);
                }
            } else if account.error.is_none() {
                rows.push(
                    Line::from(if self.jobs.is_empty() {
                        "Unavailable"
                    } else {
                        "Checking…"
                    })
                    .fg(p.sub),
                );
            }
        }
        rows
    }

    pub(super) fn render(&mut self, f: &mut Frame, accent: Color, p: &Palette, motion: bool) {
        let bounds = dialog_bounds(f.area(), 76);
        let width = bounds.width - 4;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let lines = self.rows(width as usize, accent, p, motion, now);
        let area = center_rows(bounds, lines.len() + 5);
        let x = area.x + 2;
        self.page = (area.height as usize - 5).max(1);
        self.offset = self.offset.min(lines.len().saturating_sub(self.page));
        let pending = !self.jobs.is_empty();
        let status = if pending {
            let pulse = if motion {
                ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                    [(self.requested.elapsed().as_millis() / 90 % 10) as usize]
            } else {
                "·"
            };
            format!("{pulse} Refreshing")
        } else if self.accounts.is_empty() {
            String::new()
        } else if self.page < lines.len() {
            format!(
                "{}–{} / {}",
                self.offset + 1,
                (self.offset + self.page).min(lines.len()),
                lines.len()
            )
        } else if width >= 56 {
            "Left       Resets".into()
        } else {
            "Left".into()
        };
        draw(f, x, area.y, width, "Account limits", accent);
        if status.width() + 16 <= width as usize {
            let pos = x + width - status.width() as u16;
            draw(f, pos, area.y, status.width() as u16, &status, p.sub);
        }
        for (i, line) in lines
            .into_iter()
            .skip(self.offset)
            .take(self.page)
            .enumerate()
        {
            f.render_widget(line, Rect::new(x, area.y + 2 + i as u16, width, 1));
        }
        let actions: &[&str] = if self.accounts.is_empty() {
            &["F8 accounts    Esc close", "F8 accounts  Esc"]
        } else {
            &[
                "r refresh    ↑↓ scroll    F8 accounts    Esc close",
                "r refresh   ↑↓ scroll   Esc close",
                "r refresh   F8 accounts   Esc",
                "r refresh   Esc",
                "r retry  Esc",
            ]
        };
        draw(
            f,
            x,
            area.bottom() - 1,
            width,
            shortcuts(width, actions),
            p.sub,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Dashboard {
        let entry = |label: &str, left: f64, reset: u64| QuotaLimit {
            label: label.into(),
            remaining_percent: Some(left),
            resets_at: Some(reset),
            ..Default::default()
        };
        let account = |title, plan: &str, active, limits| Account {
            title,
            active,
            received: Some(Instant::now()),
            data: Some(AccountQuota {
                plan: (!plan.is_empty()).then(|| plan.to_owned()),
                limits,
            }),
            ..Default::default()
        };
        Dashboard {
            accounts: vec![
                account(
                    "ChatGPT",
                    "Plus",
                    true,
                    vec![entry("5 hours", 72., 8500), entry("Weekly", 21., 369000)],
                ),
                account(
                    "GitHub Copilot",
                    "Pro",
                    false,
                    vec![
                        QuotaLimit {
                            remaining: Some(2130.),
                            total: Some(3000.),
                            ..entry("AI credits", 71., 580000)
                        },
                        QuotaLimit {
                            label: "Completions".into(),
                            unlimited: true,
                            ..Default::default()
                        },
                    ],
                ),
                account(
                    "Antigravity",
                    "",
                    false,
                    vec![
                        entry("Gemini · 5 hours", 8., 3000),
                        entry("Gemini · Weekly", 55., 171000),
                        entry("Claude and GPT · 5 hours", 50., 14000),
                        entry("Claude and GPT · Weekly", 0., 300000),
                    ],
                ),
            ],
            jobs: JoinSet::new(),
            requested: Instant::now(),
            tick: Instant::now(),
            offset: 0,
            page: 1,
        }
    }

    #[test]
    fn dashboard_fits_narrow_terminals_and_labels_balances_and_resets() {
        let view = fixture();
        let p = Palette::new(&Default::default());
        for w in [18, 22, 28, 36, 55, 56, 72] {
            let rows = view.rows(w, CYAN, &p, false, 0);
            for row in &rows {
                assert!(row.width() <= w, "{w}: {row}");
            }
            let plain = rows
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                plain.contains("2,130 / 3,000")
                    && plain.contains("Unlimited")
                    && plain.contains("Weekly"),
                "{plain}"
            );
            assert!(
                plain.contains("in 2h 22m") && plain.contains("in 4d 6h"),
                "{plain}"
            );
            assert!(
                rows.iter()
                    .flat_map(|l| &l.spans)
                    .any(|s| s.style.fg == Some(p.red) && s.content.contains("8%"))
            );
        }
    }

    #[test]
    fn partial_failures_keep_last_good_snapshot_and_do_not_report_a_full_reset() {
        let mut view = fixture();
        view.accounts[0].error = Some("Temporarily unavailable".into());
        let rows = view.rows(72, CYAN, &Palette::new(&Default::default()), false, 9000);
        let text = rows
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("Last reading") && text.contains("72%") && text.contains("Reset due")
        );
        assert!(text.contains("AI credits") && text.contains("Antigravity"));
        assert_eq!(amount(1250600.25), "1,250,600.25");
        assert_eq!(bar(20, 0., 1., CYAN)[0].width(), 0);
        assert_eq!(bar(20, 100., 1., CYAN)[0].width(), 20);
    }
}
