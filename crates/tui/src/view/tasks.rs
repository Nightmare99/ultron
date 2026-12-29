//! Session-local subagent inspector. Selection follows the run ID while the
//! list grows, and this view owns its draft independently of the chat input.
use super::*;
use crossterm::event::KeyCode as K;
use std::time::{Duration, Instant};
use ultron_core::{AgentRun, AgentStatus, Backend};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
enum Mode {
    #[default]
    Browse,
    Steer {
        text: String,
        cursor: usize,
    },
    Stop,
}

pub(crate) struct Monitor {
    runs: Vec<AgentRun>,
    selected: usize,
    activity: bool,
    offset: usize,
    page: usize,
    mode: Mode,
    error: Option<String>,
    tick: Instant,
    frame: usize,
    list: Vec<(Rect, usize)>,
    tabs: Rect,
    cached: Option<(u16, Formatted)>,
}

impl Monitor {
    pub(crate) fn open(b: &Backend) -> Self {
        let runs = b.agent_runs();
        let selected = runs.iter().position(|r| r.status.active()).unwrap_or(0);
        Self {
            runs,
            selected,
            activity: false,
            offset: 0,
            page: 1,
            mode: Mode::Browse,
            error: None,
            tick: Instant::now(),
            frame: 0,
            list: Vec::new(),
            tabs: Rect::default(),
            cached: None,
        }
    }
    fn refresh(&mut self, runs: Vec<AgentRun>) {
        let current = self.runs.get(self.selected);
        self.selected = current
            .and_then(|r| runs.iter().position(|next| next.id == r.id))
            .unwrap_or(0);
        let next = runs.get(self.selected);
        if current != next {
            self.cached = None;
        }
        if current.is_some_and(|r| r.status.active()) && next.is_some_and(|r| !r.status.active()) {
            if !self.activity {
                self.offset = 0;
            }
            if matches!(self.mode, Mode::Stop) {
                self.mode = Mode::Browse;
            }
        }
        self.runs = runs;
    }
    pub(crate) fn poll(&mut self, b: &Backend, motion: bool) -> bool {
        if self.tick.elapsed() < Duration::from_millis(120) {
            return false;
        }
        self.tick = Instant::now();
        let runs = b.agent_runs();
        let changed = self.runs != runs;
        if changed {
            self.refresh(runs);
        }
        let animate = motion && self.runs.iter().any(|r| r.status == AgentStatus::Running);
        if animate {
            self.frame = (self.frame + 1) % 4;
        }
        changed || animate
    }
    fn switch_view(&mut self, activity: bool) {
        self.activity = activity;
        self.offset = 0;
        self.cached = None;
    }
    fn select(&mut self, index: usize) {
        if index < self.runs.len() && matches!(self.mode, Mode::Browse) && index != self.selected {
            self.selected = index;
            self.offset = 0;
            self.cached = None;
            self.error = None;
        }
    }
    pub(crate) fn click(&mut self, x: u16, y: u16) -> bool {
        if self.tabs.contains((x, y).into()) && matches!(self.mode, Mode::Browse) {
            self.switch_view(x >= self.tabs.x + 10);
            return true;
        }
        if let Some(&(_, i)) = self.list.iter().find(|(r, _)| r.contains((x, y).into())) {
            self.select(i);
            return true;
        }
        false
    }
    pub(crate) fn wheel(&mut self, up: bool, x: u16) {
        if self.list.first().is_some_and(|(r, _)| x < r.right()) {
            self.select(if up {
                self.selected.saturating_sub(1)
            } else {
                self.selected + 1
            });
        } else {
            self.scroll(up, 3)
        }
    }
    fn scroll(&mut self, up: bool, n: usize) {
        self.offset = if up {
            self.offset.saturating_sub(n)
        } else {
            self.offset.saturating_add(n)
        };
    }
    pub(crate) fn paste(&mut self, value: &str) {
        if let Mode::Steer { text, cursor } = &mut self.mode {
            let value = value.replace(['\n', '\r', '\t'], " ");
            text.insert_str(*cursor, &value);
            *cursor += value.len();
            self.error = None;
        }
    }
    /// Return true to close the inspector.
    pub(crate) fn key(&mut self, key: K, b: &Backend) -> bool {
        self.error = None;
        if key == K::F(2) {
            return true;
        }
        if key == K::Esc {
            if matches!(self.mode, Mode::Browse) {
                return true;
            }
            self.mode = Mode::Browse;
            return false;
        }
        let Some(run) = self.runs.get(self.selected) else {
            return false;
        };
        match &mut self.mode {
            Mode::Steer { text, cursor } => {
                let prev = text[..*cursor]
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i);
                let next = *cursor + text[*cursor..].graphemes(true).next().map_or(0, str::len);
                match key {
                    K::Enter => match b.steer(&run.id, text.trim()) {
                        Ok(()) => {
                            self.mode = Mode::Browse;
                            self.offset = 0;
                            self.refresh(b.agent_runs());
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    },
                    K::Char(c) => self.paste(&c.to_string()),
                    K::Backspace => {
                        text.drain(prev..*cursor);
                        *cursor = prev;
                    }
                    K::Delete => {
                        text.drain(*cursor..next);
                    }
                    K::Left => *cursor = prev,
                    K::Right => *cursor = next,
                    K::Home => *cursor = 0,
                    K::End => *cursor = text.len(),
                    _ => {}
                }
            }
            Mode::Stop => match key {
                K::Char('y' | 'Y') => {
                    self.error = b.stop_agent(&run.id).err().map(|e| e.to_string());
                    self.mode = Mode::Browse;
                    self.refresh(b.agent_runs());
                }
                K::Char('n' | 'N') => self.mode = Mode::Browse,
                _ => {}
            },
            Mode::Browse => match key {
                K::Up | K::Char('k') => self.select(self.selected.saturating_sub(1)),
                K::Down | K::Char('j') => self.select(self.selected + 1),
                K::Tab | K::BackTab | K::Left | K::Right => {
                    self.switch_view(!self.activity);
                }
                K::Home => self.offset = 0,
                K::End => self.offset = usize::MAX,
                K::PageUp | K::PageDown => {
                    self.scroll(key == K::PageUp, self.page.saturating_sub(1).max(1))
                }
                K::Char('s') if run.status.active() => {
                    self.mode = Mode::Steer {
                        text: String::new(),
                        cursor: 0,
                    }
                }
                K::Char('x') if run.status.active() => self.mode = Mode::Stop,
                _ => {}
            },
        }
        false
    }
}

fn right(f: &mut Frame, end: u16, y: u16, text: &str, ink: Color) {
    let width = text.width() as u16;
    draw(f, end.saturating_sub(width), y, width, text, ink);
}

fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn state(status: AgentStatus, accent: Color, p: &Palette) -> (&'static str, Color) {
    match status {
        AgentStatus::Running => ("Running", accent),
        AgentStatus::Queued => ("Queued", p.sub),
        AgentStatus::Succeeded => ("Completed", p.good),
        AgentStatus::Failed => ("Failed", p.red),
        AgentStatus::TimedOut => ("Timed out", p.red),
        AgentStatus::Cancelled => ("Stopped", p.sub),
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn details(run: &AgentRun, activity: bool, width: u16, accent: Color, p: &Palette) -> Formatted {
    let mut body = Formatted::default();
    let w = width as usize;
    let label = |s: &str| Line::from(s.to_owned()).fg(accent).bold();
    for msg in &run.pending {
        let key = if run.status.active() {
            "Queued"
        } else {
            "Unsent"
        };
        body.wrap(
            Line::from(vec![
                Span::styled(format!("{key}  "), accent),
                Span::raw(msg),
            ]),
            w,
        );
    }
    if !run.pending.is_empty() {
        body.push(Line::default());
    }
    if !activity {
        body.push(label("Task"));
        body.extend(markdown(&run.task, width, accent, p.fg));
        body.push(Line::default());
        if !run.report.is_empty() {
            if run.status == AgentStatus::Failed {
                body.push(Line::from("Error").fg(p.red).bold());
                body.wrap(Line::from(run.report.clone()).fg(p.fg), w);
            } else {
                body.push(label("Report"));
                body.extend(markdown(&run.report, width, accent, p.fg));
            }
        } else if run.status.active() {
            body.push(label("Live output"));
            if !run.preview.is_empty() {
                body.extend(markdown(&run.preview, width, accent, p.fg));
            } else if run.current_tool.is_none() {
                let text = if run.status == AgentStatus::Queued {
                    "Waiting for a free agent slot."
                } else {
                    "Waiting for the model…"
                };
                body.wrap(Line::from(text).fg(p.sub), w);
            }
        } else {
            let msg = if run.status == AgentStatus::TimedOut {
                "Time limit reached."
            } else {
                "No final report."
            };
            body.push(Line::from(msg).fg(p.sub));
        }
        for path in &run.changes {
            body.wrap(Line::from(format!("+ {path}")).fg(p.good), w);
        }
    }
    if let Some(tool) = &run.current_tool {
        body.wrap(Line::from(format!("› {}", one_line(tool))).fg(accent), w);
    }
    if !activity && !run.activity.is_empty() {
        body.push(Line::default());
        body.push(label("Recent activity"));
    }
    if activity && run.activity.is_empty() && run.current_tool.is_none() {
        body.wrap(Line::from("No tools called yet.").fg(p.sub), w);
    }
    let limit = if activity { usize::MAX } else { 3 };
    for entry in run.activity.iter().rev().take(limit) {
        let ink = if entry.failed { p.red } else { p.good };
        let time = clock(entry.seconds);
        let gutter = " ".repeat(time.width() + 2);
        let input = one_line(&entry.input);
        let mut title = Line::from(vec![
            Span::styled(format!("{time}  "), p.sub),
            Span::styled(entry.tool.clone(), ink).bold(),
        ]);
        let own_line = !input.is_empty() && title.width() + input.width() + 2 > w;
        if !own_line {
            title.push_span(Span::styled(format!("  {input}"), p.fg));
        }
        body.wrap(title, w);
        let mut detail = |text: &str, color| {
            let text = if activity {
                text.to_owned()
            } else {
                elide(text, width.saturating_sub(gutter.len() as u16))
            };
            body.wrap(Line::from(format!("{gutter}{text}")).fg(color), w);
        };
        if own_line {
            detail(&input, p.fg);
        }
        if !entry.result.is_empty() {
            detail(
                &one_line(&entry.result),
                if entry.failed { p.red } else { p.sub },
            );
        }
        body.push(Line::default());
    }
    if !activity {
        if let Some(root) = &run.workspace {
            body.push(Line::default());
            body.wrap(
                Line::from(format!("Workspace  {}", root.display())).fg(p.sub),
                w,
            );
        }
        body.wrap(
            Line::from(format!(
                "Run  {}  ·  {} / {} tokens",
                run.id, run.tokens, run.max_tokens
            ))
            .fg(p.sub),
            w,
        );
    }
    body
}

fn budget(
    name: &str,
    used: u64,
    limit: u64,
    timer: bool,
    width: u16,
    accent: Color,
    p: &Palette,
) -> Line<'static> {
    let show = |n| {
        if timer {
            clock(n)
        } else if n >= 1_000_000 {
            format!("{:.1}M", n as f64 / 1_000_000.0)
        } else if n >= 10_000 {
            format!("{:.1}k", n as f64 / 1000.0).replace(".0k", "k")
        } else {
            format!("{n}")
        }
    };
    let mut amount = format!("{} / {}", show(used), show(limit));
    if name.len() + 2 + amount.len() > width as usize {
        amount = amount.replace(' ', "");
    }
    let mut line = Line::from(vec![
        Span::styled(format!("{name}  "), p.sub),
        Span::styled(amount, p.fg),
    ]);
    let n = (width as usize).saturating_sub(line.width() + 2).min(12);
    if n >= 4 && limit > 0 {
        let filled =
            ((used.min(limit) as u128 * n as u128 + limit as u128 / 2) / limit as u128) as usize;
        let color = if used >= limit.saturating_mul(9) / 10 {
            p.red
        } else {
            accent
        };
        line.push_span(Span::styled(format!("  {}", "━".repeat(filled)), color));
        line.push_span(Span::styled("━".repeat(n - filled), LINE));
    }
    line
}

impl Monitor {
    fn sidebar(&mut self, f: &mut Frame, r: Rect, accent: Color, p: &Palette) {
        let slots = (r.height / 4).max(1) as usize;
        let first = self
            .selected
            .saturating_sub(slots / 2)
            .min(self.runs.len().saturating_sub(slots));
        for (i, run) in self.runs.iter().enumerate().skip(first).take(slots) {
            let y = r.y + 4 * (i - first) as u16;
            let row = Rect::new(r.x, y, r.width - 2, 3);
            self.list.push((row, i));
            let selected = self.selected == i;
            let (status, ink) = state(run.status, accent, p);
            let x = row.x + 2;
            let width = row.width - 3;
            if selected {
                f.render_widget(Block::default().bg(p.panel), row);
                for j in 0..3 {
                    draw(f, r.x, y + j, 1, "▎", accent);
                }
            }
            let elapsed = clock(run.seconds);
            let name = elide(&run.name, width.saturating_sub(elapsed.len() as u16 + 1));
            f.render_widget(
                Line::from(name)
                    .bold()
                    .fg(if selected { accent } else { p.fg }),
                Rect::new(x, y, width, 1),
            );
            draw(
                f,
                x + width - elapsed.len() as u16,
                y,
                elapsed.len() as u16,
                &elapsed,
                p.sub,
            );
            draw(
                f,
                x,
                y + 1,
                width,
                &elide(&one_line(&run.task), width),
                if selected { p.fg } else { p.sub },
            );
            let count = run.activity.len();
            let suffix = if run.pending.is_empty() || !run.status.active() {
                format!("  ·  {count} tool{}", if count == 1 { "" } else { "s" })
            } else {
                "  ·  input queued".into()
            };
            f.render_widget(
                Line::from(vec![Span::styled(status, ink), Span::styled(suffix, p.sub)]),
                Rect::new(x, y + 2, width, 1),
            );
        }
        for y in r.y..r.bottom() {
            draw(f, r.right() - 1, y, 1, "│", LINE);
        }
    }

    pub(super) fn render(
        &mut self,
        f: &mut Frame,
        accent: Color,
        p: &Palette,
        motion: bool,
        copy: &mut [Option<CopyRow>],
    ) {
        let outer = dialog_bounds(f.area(), 116);
        self.list.clear();
        self.tabs = Rect::default();
        if self.runs.is_empty() {
            let r = center_rows(outer, 7);
            center(f, r, r.y, "Subagents", accent);
            center(f, r, r.y + 2, "No runs yet", p.fg);
            center(
                f,
                r,
                r.y + 3,
                shortcuts(
                    r.width,
                    &[
                        "Start a specialist from the agent library.",
                        "/agent NAME TASK",
                        "/agents",
                    ],
                ),
                p.sub,
            );
            center(
                f,
                r,
                r.y + 6,
                shortcuts(
                    r.width,
                    &[
                        "Enter  Browse agents     Esc  Back",
                        "Enter agents  Esc back",
                        "Enter agents · Esc",
                    ],
                ),
                accent,
            );
            return;
        }
        let active = self.runs.iter().filter(|r| r.status.active()).count();
        let count = format!("{} / {}", self.selected + 1, self.runs.len());
        let w = outer.width;
        let x = outer.x;
        let y = outer.y;
        let mut heading = Line::from(Span::styled("Subagents", accent).bold());
        if w >= 36 {
            let summary = if active == 0 {
                format!("   {} finished", self.runs.len())
            } else {
                format!("   {active} active")
            };
            heading.push_span(Span::styled(summary, p.sub));
        }
        f.render_widget(heading, Rect::new(x, y, w, 1));
        right(f, x + w, y, &count, p.sub);
        let roomy = outer.height >= 15;
        let top = y + if roomy { 2 } else { 1 };
        let footer = outer.bottom() - 1;
        let base = footer - u16::from(roomy) - u16::from(matches!(self.mode, Mode::Steer { .. }));
        let mut r = Rect::new(x, top, w, base - top);
        if w >= 80 && roomy {
            let sidebar = (w / 3).clamp(29, 36);
            self.sidebar(f, Rect::new(x, top, sidebar, r.height), accent, p);
            r.x += sidebar + 2;
            r.width -= sidebar + 2;
        }
        let run = &self.runs[self.selected];
        let (status, ink) = state(run.status, accent, p);
        let spin = if motion && run.status == AgentStatus::Running {
            ["◐ ", "◓ ", "◑ ", "◒ "][self.frame]
        } else {
            ""
        };
        let chip = format!("{spin}{status}");
        let available = (r.width as usize).saturating_sub(chip.width() + 1);
        let name = elide(&run.name, available as u16);
        let mut title = Line::from(Span::styled(name, p.fg).bold());
        let inline = r.width >= 50 && title.width() + 14 <= available;
        if inline {
            let model = elide(&run.model, (available - title.width() - 4) as u16);
            title.push_span(Span::styled(format!("  · {model}"), p.sub));
        }
        f.render_widget(title, Rect::new(r.x, top, r.width, 1));
        right(f, r.right(), top, &chip, ink);
        let mut line = top + 1;
        if roomy {
            if !inline {
                draw(f, r.x, line, r.width, &elide(&run.model, r.width), p.sub);
                line += 1;
            }
            let wide = r.width >= 50;
            let half = if wide { (r.width - 2) / 2 } else { r.width };
            f.render_widget(
                budget(
                    "Time",
                    run.seconds,
                    run.timeout_seconds,
                    true,
                    half,
                    accent,
                    p,
                ),
                Rect::new(r.x, line, half, 1),
            );
            let (xx, ww) = if wide {
                (r.x + half + 2, r.width - half - 2)
            } else {
                line += 1;
                (r.x, r.width)
            };
            f.render_widget(
                budget("Tokens", run.tokens, run.max_tokens, false, ww, accent, p),
                Rect::new(xx, line, ww, 1),
            );
            line += 2;
        }
        let tab = |selected, name: String| {
            if selected {
                Span::styled(name, accent).bold().underlined()
            } else {
                Span::styled(name, p.sub)
            }
        };
        let tabs = Line::from(vec![
            tab(!self.activity, "Overview".into()),
            Span::raw("   "),
            tab(self.activity, format!("Activity {}", run.activity.len())),
        ]);
        self.tabs = Rect::new(r.x, line, (tabs.width() as u16).min(r.width), 1);
        f.render_widget(tabs, self.tabs);
        let tabs_y = line;
        line += 1 + u16::from(roomy);
        let width = r.width - 1;
        if self.cached.as_ref().is_none_or(|(w, _)| *w != width) {
            self.cached = Some((width, details(run, self.activity, width, accent, p)));
        }
        let body = &self.cached.as_ref().unwrap().1;
        self.page = (base - line) as usize;
        let max = body.len().saturating_sub(self.page);
        self.offset = self.offset.min(max);
        for (i, row) in body.iter().skip(self.offset).take(self.page).enumerate() {
            let yy = line + i as u16;
            f.render_widget(row, Rect::new(r.x, yy, width, 1));
            copy[yy as usize] = Some(body.copy_row(self.offset + i, r.x, width));
        }
        if max > 0 && self.page > 0 {
            let h = (self.page * self.page / body.len()).max(1);
            let pos = self.offset * (self.page - h) / max;
            for j in 0..self.page {
                let color = if (pos..pos + h).contains(&j) {
                    accent
                } else {
                    LINE
                };
                draw(f, r.right() - 1, line + j as u16, 1, "▏", color);
            }
            if r.width >= 38 {
                let rows = format!(
                    "{}–{} / {}",
                    self.offset + 1,
                    self.offset + self.page,
                    body.len()
                );
                if rows.len() + (self.tabs.width as usize) < r.width as usize {
                    right(f, r.right(), tabs_y, &rows, p.sub);
                }
            }
        }
        let hint = match &self.mode {
            Mode::Stop => {
                let suffix = "  y stop  Esc cancel";
                let name = elide(&run.name, w.saturating_sub(suffix.len() as u16 + 6));
                let ask = format!("Stop {name}?{suffix}");
                draw(
                    f,
                    x,
                    footer,
                    w,
                    shortcuts(w, &[&ask, "Stop run?  y / n"]),
                    p.red,
                );
                return;
            }
            Mode::Steer { text, cursor } => {
                let field = Rect::new(x, footer - 1, w, 1);
                f.render_widget(Block::default().bg(p.panel), field);
                draw(f, x + 1, footer - 1, 6, "Steer", accent);
                let (rows, row, col) = draft_rows(text, *cursor, (w - 9) as usize);
                draw(f, x + 7, footer - 1, w - 8, rows[row], p.fg);
                f.set_cursor_position((x + 7 + col, footer - 1));
                shortcuts(
                    w,
                    &[
                        "Enter  Queue for the next model call     Esc  Cancel",
                        "Enter  Queue    Esc  Cancel",
                        "Enter send  Esc back",
                    ],
                )
            }
            Mode::Browse if run.status.active() => shortcuts(
                w,
                &[
                    "↑↓  Agent     Tab  View     PgUp/Dn  Scroll     s  Steer     x  Stop     Esc  Back",
                    "↑↓ Agent   Tab View   PgUp/Dn Scroll   s Steer   x Stop   Esc Back",
                    "↑↓ Agent  Tab View  s Steer  x Stop  Esc Back",
                    "↑↓  Tab  s Steer  x Stop  Esc",
                    "↑↓ Tab s/x Esc",
                ],
            ),
            Mode::Browse => shortcuts(
                w,
                &[
                    "↑↓  Agent     Tab  View     PgUp/Dn  Scroll     Home/End  Jump     Esc  Back",
                    "↑↓ Agent   Tab View   PgUp/Dn Scroll   Esc Back",
                    "↑↓ Agent  Tab View  Esc Back",
                    "↑↓ Agent  Tab  Esc",
                ],
            ),
        };
        if let Some(e) = &self.error {
            draw(f, x, footer, w, &elide(e, w), p.red);
        } else {
            draw(f, x, footer, w, hint, p.sub);
        }
    }
    pub(crate) fn empty(&self) -> bool {
        self.runs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultron_core::{AgentActivity, Store};

    fn run(id: &str, status: AgentStatus) -> AgentRun {
        AgentRun {
            id: id.into(),
            name: format!("{id}-reviewer"),
            model: "ollama:fixture".into(),
            task: "Verify **retries** and check café/源.rs".into(),
            status,
            seconds: 31,
            timeout_seconds: 900,
            tokens: 6000,
            max_tokens: 12000,
            current_tool: None,
            pending: vec![],
            activity: vec![AgentActivity {
                seconds: 3,
                tool: "read_file".into(),
                input: "src/very_long_filename.rs".into(),
                result: "first line".into(),
                failed: false,
            }],
            preview: "Checking the budget".into(),
            report: if status == AgentStatus::Succeeded {
                format!("**Verified**\n{}done", "evidence\n".repeat(50))
            } else {
                String::new()
            },
            workspace: None,
            changes: vec![],
        }
    }

    fn screen(m: &mut Monitor, w: u16, h: u16, motion: bool) -> String {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        let mut copy = vec![None; h as usize];
        t.draw(|f| {
            m.render(
                f,
                CYAN,
                &Palette::new(&Default::default()),
                motion,
                &mut copy,
            )
        })
        .unwrap();
        t.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }
    #[test]
    fn selection_and_actions_follow_the_run_even_when_new_work_arrives() {
        let d = tempfile::tempdir().unwrap();
        let b =
            Backend::open(Store::new(d.path().into(), d.path().join("state")).unwrap()).unwrap();
        let mut m = Monitor::open(&b);
        m.refresh(vec![run("first", AgentStatus::Running)]);
        m.key(K::Char('s'), &b);
        m.paste("review café界");
        m.key(K::Backspace, &b);
        m.refresh(vec![
            run("new", AgentStatus::Queued),
            run("first", AgentStatus::Running),
        ]);
        m.key(K::Up, &b);
        assert_eq!(m.selected, 1);
        m.key(K::Enter, &b);
        assert!(m.error.is_some());
        assert!(screen(&mut m, 90, 22, false).contains("review café"));
        assert!(!m.key(K::Esc, &b));
        m.key(K::Char('x'), &b);
        assert!(screen(&mut m, 90, 22, false).contains("Stop first-reviewer?"));
        m.refresh(vec![
            run("new", AgentStatus::Running),
            run("first", AgentStatus::Succeeded),
        ]);
        assert!(matches!(m.mode, Mode::Browse));
        let s = screen(&mut m, 106, 28, false);
        assert!(s.contains("Verified") && !s.contains("**Verified**"));
        m.key(K::End, &b);
        assert!(screen(&mut m, 106, 28, false).contains("Run  first"));
        m.key(K::Tab, &b);
        assert!(screen(&mut m, 106, 28, false).contains("src/very_long_filename.rs"));
        assert!(m.click(m.list[0].0.x, m.list[0].0.y));
        assert_eq!(m.selected, 0);
        assert!(m.key(K::F(2), &b));
    }

    #[test]
    fn tiny_portrait_and_wide_views_keep_controls_and_respect_reduced_motion() {
        let d = tempfile::tempdir().unwrap();
        let b =
            Backend::open(Store::new(d.path().into(), d.path().join("state")).unwrap()).unwrap();
        let mut m = Monitor::open(&b);
        m.refresh(vec![
            run("live", AgentStatus::Running),
            run("other", AgentStatus::Failed),
        ]);
        for (w, h) in [
            (22, 7),
            (22, 15),
            (36, 42),
            (83, 20),
            (84, 15),
            (110, 34),
            (170, 65),
        ] {
            let still = screen(&mut m, w, h, false);
            assert!(still.contains("Esc") && still.contains("Running"));
            let margin = usize::from(h >= 24);
            assert!(
                still
                    .chars()
                    .skip(margin * w as usize)
                    .take(w as usize)
                    .collect::<String>()
                    .contains("Subagents")
            );
            assert!(
                still
                    .chars()
                    .skip((h as usize - 1 - margin) * w as usize)
                    .take(w as usize)
                    .collect::<String>()
                    .contains("Esc")
            );
            if h > 40 {
                assert!(m.page >= h as usize - 14);
            }
            assert!(!still.contains('◐'));
            assert!(screen(&mut m, w, h, true).contains('◐'));
            m.key(K::Char('s'), &b);
            m.paste("compare 源.rs and é".repeat(4).as_str());
            assert!(screen(&mut m, w, h, false).contains("Steer"));
            m.key(K::Esc, &b);
        }
    }
}
