//! Browse a live session's process groups. The list follows command IDs, so
//! a newly launched job cannot take the place of one awaiting confirmation.
use super::*;
use ansi_to_tui::IntoText;
use crossterm::event::KeyCode as K;
use std::time::{Duration, Instant};
use ultron_core::{Backend, ShellOutput, ShellPage, ShellRun, ShellStatus};

struct Output {
    width: u16,
    start: u64,
    next: u64,
    rows: Formatted,
}

pub(crate) struct Monitor {
    runs: Vec<ShellRun>,
    selected: usize,
    list: Vec<(Rect, usize)>,
    expanded: bool,
    confirm: bool,
    error: Option<String>,
    tick: Instant,
    page: ShellPage,
    output: Option<Output>,
    scroll: usize,
    limit: usize,
    height: usize,
    follow: bool,
}

impl Monitor {
    pub(crate) fn open(b: &Backend) -> Self {
        Self {
            runs: b.shell_runs(),
            selected: 0,
            list: vec![],
            expanded: false,
            confirm: false,
            error: None,
            tick: Instant::now(),
            page: ShellPage::Tail,
            output: None,
            scroll: 0,
            limit: 0,
            height: 1,
            follow: true,
        }
    }

    pub(crate) fn poll(&mut self, b: &Backend) -> bool {
        if self.tick.elapsed() < Duration::from_millis(200) {
            return false;
        }
        self.tick = Instant::now();
        self.refresh(b.shell_runs());
        true
    }

    fn refresh(&mut self, runs: Vec<ShellRun>) {
        if let Some(old) = self.runs.get(self.selected)
            && let Some(index) = runs.iter().position(|r| r.id == old.id)
        {
            let new = &runs[index];
            self.selected = index;
            if new.status != old.status || new.output_bytes != old.output_bytes {
                if !self.follow
                    && self.page == ShellPage::Tail
                    && let Some(out) = &self.output
                {
                    self.page = ShellPage::From(out.start);
                }
                self.output = None;
            }
            if new.status != ShellStatus::Running {
                self.confirm = false;
            }
        } else {
            self.select(0);
        }
        self.runs = runs;
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.runs.len().saturating_sub(1));
        self.confirm = false;
        self.error = None;
        self.show(ShellPage::Tail, true);
    }

    fn show(&mut self, page: ShellPage, bottom: bool) {
        self.follow = page == ShellPage::Tail;
        self.page = page;
        self.output = None;
        self.scroll = if bottom { usize::MAX } else { 0 };
    }

    fn scroll_by(&mut self, up: bool, n: usize) {
        let Some(out) = &self.output else { return };
        self.follow = false;
        if up {
            if self.scroll == 0 && out.start > 0 {
                self.show(ShellPage::Before(out.start), true);
            } else {
                self.scroll = self.scroll.saturating_sub(n);
            }
        } else if self.scroll == self.limit && out.next < self.runs[self.selected].output_bytes {
            self.show(ShellPage::From(out.next), false);
        } else {
            self.scroll = (self.scroll + n).min(self.limit);
            if self.scroll == self.limit && out.next >= self.runs[self.selected].output_bytes {
                self.follow = true;
                self.page = ShellPage::Tail;
            }
        }
    }

    fn move_selection(&mut self, up: bool) {
        let next = if up {
            self.selected.saturating_sub(1)
        } else {
            self.selected + 1
        };
        if next != self.selected && next < self.runs.len() {
            self.select(next);
        }
    }

    pub(crate) fn click(&mut self, x: u16, y: u16) -> bool {
        if let Some((_, i)) = self.list.iter().find(|(r, _)| r.contains((x, y).into())) {
            self.select(*i);
            return true;
        }
        false
    }

    pub(crate) fn wheel(&mut self, up: bool, x: u16, y: u16) {
        if self.confirm {
            return;
        }
        if self.list.iter().any(|(r, _)| r.contains((x, y).into())) {
            self.move_selection(up);
        } else {
            self.scroll_by(up, 3);
        }
    }

    pub(crate) fn key(&mut self, key: K, b: &Backend) -> bool {
        if key == K::F(12) {
            return true;
        }
        self.error = None;
        if self.confirm {
            if key == K::Enter {
                self.error = b
                    .stop_shell(&self.runs[self.selected].id)
                    .err()
                    .map(|e| e.to_string());
                self.refresh(b.shell_runs());
            }
            self.confirm = false;
            return false;
        }
        match key {
            K::Esc if self.expanded => self.expanded = false,
            K::Esc => return true,
            _ if self.runs.is_empty() => {}
            K::Char('x') => self.confirm = self.runs[self.selected].status == ShellStatus::Running,
            K::Enter => self.expanded = !self.expanded,
            K::Up | K::Down if self.expanded => self.scroll_by(key == K::Up, 1),
            K::Up | K::Down => self.move_selection(key == K::Up),
            K::PageUp | K::PageDown => {
                self.scroll_by(key == K::PageUp, self.height.saturating_sub(1).max(1))
            }
            K::Home => self.show(ShellPage::From(0), false),
            K::End => self.show(ShellPage::Tail, true),
            _ => {}
        }
        false
    }

    fn sidebar(&mut self, f: &mut Frame, area: Rect, accent: Color, p: &Palette) {
        let stride = if area.height >= 11 { 3 } else { 2 };
        let count = ((area.height + stride - 2) / stride) as usize;
        if count == 0 {
            return;
        }
        let skip = self
            .selected
            .saturating_sub(count / 2)
            .min(self.runs.len().saturating_sub(count));
        for (row, (i, run)) in self
            .runs
            .iter()
            .enumerate()
            .skip(skip)
            .take(count)
            .enumerate()
        {
            let y = area.y + row as u16 * stride;
            let r = Rect::new(area.x, y, area.width, 2);
            self.list.push((
                Rect::new(area.x, y, area.width, stride.min(area.bottom() - y)),
                i,
            ));
            let selected = i == self.selected;
            if selected {
                f.render_widget(Block::default().bg(p.panel), r);
                for j in 0..2 {
                    draw(f, r.x, y + j, 1, "▎", accent);
                }
            }
            let x = area.x + 2;
            let w = area.width - 3;
            let (status, ink) = state(run.status, accent, p);
            let tag = if run.background {
                "BG"
            } else if run.subagent.is_some() {
                "AG"
            } else {
                ""
            };
            let stamp = timestamp(run, false);
            let left = if tag.is_empty() {
                stamp
            } else {
                format!("{stamp}  {tag}")
            };
            let sw = (status.width() as u16).min(w.saturating_sub(left.width() as u16 + 1));
            draw(f, x, y, w, &left, p.sub);
            draw(f, x + w - sw, y, sw, &elide(&status, sw), ink);
            let command = clean(&run.command)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            draw(
                f,
                x,
                y + 1,
                w,
                &elide(&command, w),
                if selected { accent } else { p.fg },
            );
        }
    }

    pub(super) fn render(
        &mut self,
        f: &mut Frame,
        b: &Backend,
        accent: Color,
        p: &Palette,
        copy: &mut [Option<CopyRow>],
    ) {
        let r = content_bounds(f.area());
        self.list.clear();
        let active = self
            .runs
            .iter()
            .filter(|r| r.status == ShellStatus::Running)
            .count();
        let roomy = r.height >= 16;
        let footer = r.bottom() - 1;
        let y = r.y + 1 + u16::from(roomy);
        let mut body = Rect::new(r.x, y, r.width, footer - y - u16::from(roomy));
        let mut heading = Line::from(Span::styled("Bash", accent).bold());
        if !self.runs.is_empty() {
            let count = format!("{} / {}", self.selected + 1, self.runs.len());
            if r.width as usize >= 38 + count.len() {
                heading.push_span(Span::styled(
                    format!("   {active} running   ·   Newest first"),
                    p.sub,
                ));
            } else if r.width as usize >= 20 + count.len() {
                heading.push_span(Span::styled(format!("   {active} running"), p.sub));
            }
            let w = count.width() as u16;
            draw(f, r.right() - w, r.y, w, &count, p.sub);
        }
        f.render_widget(heading, Rect::new(r.x, r.y, r.width, 1));
        if self.runs.is_empty() {
            let mid = body.y + body.height / 2;
            center(f, body, mid - 1, "No commands yet", p.fg);
            let hint = shortcuts(
                r.width,
                &[
                    "Shell commands appear here when they start.",
                    "Waiting for a command",
                    "Waiting for Bash",
                ],
            );
            f.render_widget(
                Line::from(hint).fg(p.sub).centered(),
                Rect::new(r.x, mid + 1, r.width, 1),
            );
            draw(f, r.x, footer, r.width, "Esc  Back", p.sub);
            return;
        }
        if !self.expanded {
            if r.width >= 86 {
                let side = (r.width / 3).clamp(32, 62);
                self.sidebar(f, Rect::new(body.x, body.y, side, body.height), accent, p);
                body.x += side + 3;
                body.width -= side + 3;
            } else if body.height >= 8 {
                let rows = if body.height >= 30 && self.runs.len() >= 4 {
                    11
                } else {
                    (body.height / 6).clamp(1, 5).min(self.runs.len() as u16) * 2
                };
                self.sidebar(f, Rect::new(body.x, body.y, body.width, rows), accent, p);
                body.y += rows + 1;
                body.height -= rows + 1;
            }
        }
        let run = &self.runs[self.selected];
        let (status, ink) = state(run.status, accent, p);
        let w = body.width;
        let kind = if run.background {
            "Background"
        } else {
            "Foreground"
        };
        let elapsed = if run.elapsed.as_secs() < 1 {
            format!("{} ms", run.elapsed.as_millis())
        } else {
            format!("{:.1}s", run.elapsed.as_secs_f32())
        };
        let mut info = Line::from(Span::styled(status, ink).bold());
        let stamp = timestamp(run, w >= 64);
        let agent = run
            .subagent
            .as_ref()
            .map(|id| format!("Agent {id}"))
            .unwrap_or_default();
        let job = if run.background {
            format!("Job {}", run.id)
        } else {
            String::new()
        };
        for item in [&stamp[..], kind, &elapsed, &agent, &job] {
            if !item.is_empty() && info.width() + 3 + item.width() <= w as usize {
                info.push_span(Span::styled(format!("   {item}"), p.sub));
            }
        }
        f.render_widget(info, Rect::new(body.x, body.y, w, 1));
        body.y += 1;
        body.height -= 1;
        if self.output.as_ref().is_none_or(|out| out.width != w) {
            let data = b
                .shell_output(&run.id, self.page)
                .unwrap_or_else(|err| ShellOutput {
                    text: err.to_string(),
                    ..Default::default()
                });
            self.output = Some(output(run, data, w, accent, p));
        }
        let out = self.output.as_ref().unwrap();
        self.height = body.height as usize;
        self.limit = out.rows.len().saturating_sub(self.height);
        self.scroll = if self.follow {
            self.limit
        } else {
            self.scroll.min(self.limit)
        };
        for (row, (idx, line)) in out
            .rows
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(self.height)
            .enumerate()
        {
            let y = body.y + row as u16;
            copy[y as usize] = Some(out.rows.copy_row(idx, body.x, w));
            f.render_widget(line, Rect::new(body.x, y, w, 1));
        }
        let hint = if self.confirm {
            shortcuts(
                r.width,
                &[
                    "Stop this command?    Enter  Terminate    Esc  Keep running",
                    "Enter stop   Esc cancel",
                    "Stop?  ↵ yes  Esc no",
                ],
            )
        } else if self.expanded && run.status != ShellStatus::Running {
            shortcuts(
                r.width,
                &[
                    "↑↓  Scroll   PgUp/Dn  Page   Home/End  First/latest   Esc  List",
                    "↑↓ Scroll   Esc List",
                ],
            )
        } else if self.expanded {
            shortcuts(
                r.width,
                &[
                    "↑↓  Scroll   PgUp/Dn  Page   Home/End  First/latest   x  Stop   Esc  List",
                    "↑↓ Scroll   x Stop   Esc List",
                    "↑↓   x Stop   Esc",
                ],
            )
        } else if run.status == ShellStatus::Running {
            shortcuts(
                r.width,
                &[
                    "↑↓  Commands    PgUp/Dn  Output    Enter  Expand    x  Stop command    Esc  Back",
                    "↑↓ Select   Enter Expand   x Stop   Esc Back",
                    "↑↓  ↵ Expand  x Stop  Esc",
                    "↑↓  ↵  x Stop  Esc",
                ],
            )
        } else {
            shortcuts(
                r.width,
                &[
                    "↑↓  Commands    PgUp/Dn  Output    Home/End  First/latest    Enter  Expand    Esc  Back",
                    "↑↓ Select   PgUp/Dn Output   Enter Expand   Esc Back",
                    "↑↓ Select   ↵ Expand   Esc Back",
                    "↑↓  ↵ Expand  Esc",
                ],
            )
        };
        let (hint, color) = if let Some(err) = &self.error {
            (err.as_str(), p.red)
        } else if self.confirm {
            (hint, p.red)
        } else {
            (hint, p.sub)
        };
        draw(f, r.x, footer, r.width, &elide(hint, r.width), color);
        let bytes = if out.start > 0 || out.next < run.output_bytes {
            format!("{}–{} / {} B", out.start + 1, out.next, run.output_bytes)
        } else {
            format!("{} B", run.output_bytes)
        };
        if !self.confirm && hint.width() + bytes.width() + 2 <= r.width as usize {
            let len = bytes.width() as u16;
            draw(f, r.right() - len, footer, len, &bytes, p.sub);
        }
    }
}

fn state(status: ShellStatus, accent: Color, p: &Palette) -> (String, Color) {
    match status {
        ShellStatus::Running => ("Running".into(), accent),
        ShellStatus::Exited(0) => ("Exit 0".into(), p.good),
        ShellStatus::Exited(code) => (format!("Exit {code}"), p.red),
        ShellStatus::TerminatedByUser => ("Stopped by you".into(), p.sub),
        ShellStatus::Stopped => ("Stopped".into(), p.sub),
        ShellStatus::TimedOut => ("Timed out".into(), p.red),
    }
}

fn timestamp(run: &ShellRun, full: bool) -> String {
    let t = run.started_at;
    let clock = format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second());
    if full {
        format!("{} {clock}", t.date())
    } else {
        clock
    }
}

pub(super) fn clean(text: &str) -> String {
    text.replace('\t', "    ")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect()
}

pub(super) fn terminal_lines(text: &str) -> Vec<Line<'static>> {
    let mut parsed = text
        .as_bytes()
        .into_text()
        .unwrap_or_else(|_| Text::raw(clean(text)));
    for line in &mut parsed.lines {
        for span in &mut line.spans {
            span.content = clean(&span.content).into();
        }
    }
    parsed.lines
}

fn output(run: &ShellRun, data: ShellOutput, width: u16, accent: Color, p: &Palette) -> Output {
    let mut rows = Formatted::default();
    let w = width as usize;
    if data.start == 0 {
        for line in clean(&run.command).lines() {
            rows.wrap(Line::from(line).fg(accent).bold(), w);
        }
        rows.push(Line::default());
    }
    if data.text.is_empty() {
        let text = if run.status == ShellStatus::Running {
            "Waiting for output…"
        } else {
            "No output"
        };
        rows.push(Line::from(text).fg(p.sub));
    } else {
        for line in terminal_lines(&data.text) {
            rows.wrap(line, w);
        }
    }
    Output {
        width,
        start: data.start,
        next: data.next,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultron_core::Store;

    fn run(id: &str) -> ShellRun {
        ShellRun {
            id: id.into(),
            command: format!("echo {id} 界"),
            background: id == "server",
            subagent: None,
            started_at: std::time::SystemTime::now().into(),
            elapsed: Duration::from_millis(340),
            status: ShellStatus::Running,
            output_bytes: 0,
        }
    }

    #[test]
    fn incoming_commands_do_not_redirect_a_stop_and_tiny_layouts_keep_controls() {
        let dir = tempfile::tempdir().unwrap();
        let b =
            Backend::open(Store::new(dir.path().into(), dir.path().join("data")).unwrap()).unwrap();
        let mut m = Monitor::open(&b);
        m.refresh(vec![run("server")]);
        m.key(K::Char('x'), &b);
        m.refresh(vec![run("test"), run("server")]);
        assert!(m.confirm);
        assert_eq!(m.selected, 1);
        assert!(!m.key(K::Esc, &b));
        assert!(!m.confirm);
        for (w, h) in [(22, 7), (32, 40), (80, 24), (90, 12), (140, 50)] {
            let mut t = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            let p = Palette::new(&Default::default());
            let mut copy = vec![None; h as usize];
            for expanded in [false, true] {
                m.expanded = expanded;
                t.draw(|f| m.render(f, &b, CYAN, &p, &mut copy)).unwrap();
                let text = t
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect::<String>();
                assert!(
                    text.contains("Bash") && text.contains("Running") && text.contains("Esc"),
                    "{text}"
                );
                if expanded {
                    assert!(m.list.is_empty());
                }
            }
        }
        m.refresh(vec![ShellRun {
            status: ShellStatus::Exited(0),
            ..run("server")
        }]);
        m.key(K::Char('x'), &b);
        assert!(!m.confirm);
    }

    #[test]
    fn command_output_is_plain_terminal_text_with_wraps_and_safe_color() {
        let output = output(
            &run("test"),
            ShellOutput {
                text: "\x1b[32msuccess\x1b[0m\nlong line wrapping across a narrow terminal\n\nlast"
                    .into(),
                ..Default::default()
            },
            21,
            CYAN,
            &Palette::new(&Default::default()),
        );
        let text = output
            .rows
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("success") && !text.contains('\x1b'));
        assert!(text.contains("\n\nlast"));
        assert!(output.rows.iter().all(|row| row.width() <= 21));
    }
}
