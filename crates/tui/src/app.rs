use super::*;
use crate::{
    settings::{Action, Editor},
    view,
};
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, KeyCode as K, KeyEvent, KeyEventKind,
        KeyModifiers as M,
    },
    execute,
    style::Print,
    terminal::SetTitle,
};
use serde_json::json;
use std::{
    collections::VecDeque,
    process::Command,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
const COMMANDS: &[(&str, &str)] = &[
    ("model", "Choose a model"),
    ("models", "Add or edit models"),
    ("appearance", "Customize logo and colors"),
    ("refresh", "Refresh account models"),
    ("openai-login", "Connect ChatGPT"),
    ("copilot-login", "Connect GitHub Copilot"),
    ("antigravity-login", "Connect Google · unofficial"),
    ("effort", "Set reasoning effort"),
    ("fork", "Continue in a separate copy · optional name"),
    ("restore", "Resume a conversation"),
    ("import", "Import an external conversation"),
    ("changes", "Review file edits"),
    ("undo", "Undo the last file edit"),
    ("compact", "Summarize conversation context"),
    ("compact-model", "Select a summary model or follow chat"),
    ("skills", "Browse skills"),
    ("agent", "Run a specialist"),
    ("workflow", "Run a saved prompt"),
    ("agents", "Browse available agents"),
    ("tasks", "Review specialist runs"),
    ("bash", "Shell commands, output and background jobs · F12"),
    ("todos", "View the complete task list"),
    ("stop", "Stop a task by ID"),
    ("steer", "Send a task ID and follow-up"),
    ("loop", "Repeat a goal until interrupted"),
    ("memories", "Search memories"),
    ("remember", "Save a workspace memory"),
    ("forget", "Delete a memory by ID"),
    ("revise", "Edit memory by ID and text"),
    ("theme", "Change colors"),
    ("motion", "Toggle animation"),
    ("history", "Browse saved conversations"),
    ("resume", "Resume a conversation by name"),
    ("rename", "Name this conversation"),
    ("new", "Start a new conversation"),
    ("logs", "Search diagnostics · session, errors or text"),
    ("usage", "Context, cache and estimated costs"),
    ("cost", "Conversation costs by model and task"),
    ("quota", "Account limits, credits and reset times · F10"),
    ("mcp", "Test MCP servers and list tools"),
    ("updates", "Check for a new Ultron release"),
    ("config", "Open settings"),
    ("settings", "Open settings"),
    ("reload", "Restart in this session"),
    ("help", "Keyboard shortcuts"),
    ("clear", "Start a new session"),
    ("exit", "Quit Ultron"),
    ("quit", "Quit Ultron"),
    ("q", "Quit Ultron"),
];
pub(crate) fn todo_tool(name: &str) -> bool {
    matches!(name, "todo_read" | "todo_update" | "todo_write")
}
pub struct Question {
    pub offset: usize,
    pub page: usize,
    pub prompt: String,
    pub approval: bool,
    pub choices: Option<ultron_core::Choices>,
    pub selected: usize,
    pub checked: Vec<usize>,
    reply: oneshot::Sender<String>,
}
type Point = (u16, u16);
struct Selection {
    start: Point,
    end: Point,
    released: bool,
}
struct Review {
    changes: Vec<ultron_core::Change>,
    index: usize,
    confirm: Option<bool>,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Composer {
    #[default]
    Compact,
    Write,
    Preview {
        offset: usize,
        page: usize,
    },
}
impl Composer {
    pub fn expanded(self) -> bool {
        self != Self::Compact
    }
    pub fn preview(self) -> bool {
        matches!(self, Self::Preview { .. })
    }
    fn toggle(&mut self) {
        *self = if self.preview() {
            Self::Write
        } else {
            Self::Preview { offset: 0, page: 1 }
        };
    }
}

pub struct App {
    pub available_release: Option<String>,
    update_check: Option<oneshot::Receiver<Result<ultron_core::Release>>>,
    review: Option<Review>,
    selection: Option<Selection>,
    clipboard: Option<arboard::Clipboard>,
    toast: Option<(Instant, String)>,
    pub b: Backend,
    pub cache: view::ChatCache,
    pub activity: view::activity::View,
    pub copy: Vec<Option<view::CopyRow>>,
    pub typing: Option<view::Typing>,
    pub library: Option<library::Library>,
    pub preferences: Option<config::Preferences>,
    pub quota: Option<view::quota::Dashboard>,
    pub tasks: Option<view::tasks::Monitor>,
    pub bash: Option<view::bash::Monitor>,
    pub editor: Option<Editor>,
    pub updates: std::collections::BTreeMap<usize, ultron_core::FileUpdate>,
    pub review_update: Option<ultron_core::FileUpdate>,
    pub logo: Option<image::GrayImage>,
    pub log: Vec<(String, String)>,
    pub todos: Vec<ultron_core::Todo>,
    pub input: String,
    pub cursor: usize,
    pub choices: Vec<(String, String)>,
    skill_names: Option<Vec<(String, String)>>,
    clanker_sessions: Option<Vec<(String, String)>>,
    pub selected: usize,
    pub task: Option<tokio::task::JoinHandle<()>>,
    pub scroll: usize,
    pub started: Instant,
    pub intro: bool,
    pub motion: bool,
    pub feedback: view::Feedback,
    pub compacting: Option<(Instant, Compaction)>,
    reduced: bool,
    pub question: Option<Question>,
    pub composer: Composer,
    pub png: Option<Vec<u8>>,
    pub context: ultron_core::ContextUsage,
    pub usage: ultron_core::UsageReport,
    pub usage_metric: view::usage::Metric,
    pub cell_aspect: f64,
    pub tokens: u64,
    pub input_tokens: u64,
    pub cache_read: u64,
    pub cache_written: u64,
    pub branch: String,
    pub panel: Option<(String, String)>,
    pub loop_goal: Option<String>,
    pub pending: VecDeque<String>,
    pub running_model: Option<String>,
    deferred: Vec<String>,
    accepting: bool,
    account_task: bool,
    pub elapsed: Instant,
    queue: VecDeque<Question>,
    tx: Sender,
    rx: tokio::sync::mpsc::UnboundedReceiver<Event>,
    retiring: Option<tokio::task::JoinHandle<()>>,
    history: Vec<String>,
    hist: usize,
    unsent: String,
    pub title: String,
    streaming: bool,
    quit: bool,
    reload: bool,
    draft: (String, usize, Composer),
}
fn build_app(b: Backend, no_motion: bool) -> Result<App> {
    let (tx, rx) = channel();
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().into())
        .unwrap_or_default();
    let session = b.store.load_or_new(&b.session)?;
    let context = b.context_usage(&session);
    let mut history = b.store.command_history()?;
    if history.is_empty() {
        history = session
            .transcript
            .iter()
            .filter(|(r, _)| r == "You")
            .map(|(_, t)| t.clone())
            .collect();
    }
    let reduced = no_motion || std::env::var_os("REDUCE_MOTION").is_some();
    let motion = b.settings.motion && !reduced;
    let mut app = App {
        available_release: None,
        update_check: None,
        review: None,
        selection: None,
        clipboard: None,
        toast: None,
        logo: view::load_logo(&b.settings.logo).ok(),
        cache: Default::default(),
        activity: Default::default(),
        copy: vec![],
        typing: None,
        library: None,
        preferences: None,
        quota: None,
        tasks: None,
        bash: None,
        editor: None,
        updates: Default::default(),
        review_update: None,
        todos: b.store.todos(&b.session).unwrap_or_default(),
        usage: b.usage().unwrap_or_default(),
        usage_metric: Default::default(),
        cell_aspect: 2.0,
        b,
        log: Vec::new(),
        input: String::new(),
        cursor: 0,
        choices: vec![],
        skill_names: None,
        clanker_sessions: None,
        selected: 0,
        task: None,
        scroll: 0,
        started: Instant::now(),
        reduced,
        intro: motion,
        motion,
        feedback: Default::default(),
        compacting: None,
        question: None,
        composer: Composer::Compact,
        png: None,
        context,
        tokens: 0,
        input_tokens: 0,
        cache_read: 0,
        cache_written: 0,
        branch,
        panel: None,
        loop_goal: None,
        pending: Default::default(),
        running_model: None,
        deferred: vec![],
        accepting: false,
        account_task: false,
        elapsed: Instant::now(),
        queue: Default::default(),
        tx,
        rx,
        retiring: None,
        hist: history.len(),
        title: String::new(),
        unsent: String::new(),
        history,
        streaming: false,
        quit: false,
        reload: false,
        draft: Default::default(),
    };
    app.restore(session);
    Ok(app)
}
fn terminal_title(name: &str) -> String {
    // Session names may come from imported files. OSC must never contain
    // terminal control characters, including BEL, ESC or a C1 terminator.
    let clean: String = name.chars().filter(|c| !c.is_control()).take(96).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "Ultron".into()
    } else {
        format!("{clean} · Ultron")
    }
}

pub async fn start(b: Backend, no_motion: bool, settings: bool) -> Result<()> {
    let mut a = build_app(b, no_motion)?;
    if settings {
        a.intro = false;
        a.preferences = Some(Default::default());
    }
    if a.b.settings.check_updates && std::env::var_os("ULTRON_NO_UPDATE_CHECK").is_none() {
        a.check_updates(false);
    }
    let mut terminal = ratatui::init();
    a.cell_aspect = view::usage::cell_aspect();
    struct Capture {
        enhanced_keys: bool,
        saved_title: bool,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            if self.saved_title {
                let _ = execute!(io::stdout(), Print("\x1b[23;0t"));
            }
            if self.enhanced_keys {
                let _ = execute!(io::stdout(), event::PopKeyboardEnhancementFlags);
            }
            let _ = execute!(
                io::stdout(),
                event::DisableMouseCapture,
                DisableBracketedPaste
            );
        }
    }
    // Ask terminals that support CSI-u to distinguish Ctrl+Enter from
    // Return. Legacy Windows input supplies modifier state directly.
    let capture = Capture {
        // Save the window and icon titles once, then restore them on exit.
        saved_title: execute!(io::stdout(), Print("\x1b[22;0t")).is_ok(),
        enhanced_keys: execute!(
            io::stdout(),
            event::PushKeyboardEnhancementFlags(
                event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            )
        )
        .is_ok(),
    };
    let result = (|| -> Result<()> {
        execute!(
            io::stdout(),
            EnableBracketedPaste,
            event::EnableMouseCapture
        )?;
        let mut last_title = None;
        let mut dirty = true;
        let mut repaint_at = None;
        while !a.quit {
            // A PTY can report the new width before its emulator has finished
            // reflowing. Keep drawing during a drag, then invalidate the diff
            // once more at the settled size so no unchanged cells go missing.
            if repaint_at.is_some_and(|at| Instant::now() >= at) {
                terminal.resize(terminal.size()?.into())?;
                repaint_at = None;
                dirty = true;
            }
            dirty |= a.poll_updates();
            if let Some(quota) = &mut a.quota {
                dirty |= quota.poll(&a.b.store);
            }
            for _ in 0..512 {
                if let Ok(e) = a.rx.try_recv() {
                    a.event(e);
                    dirty = true
                } else {
                    break;
                }
            }
            if a.retiring.as_ref().is_some_and(|task| task.is_finished()) {
                a.retiring = None;
                let _ = a.refresh_context();
                dirty = true;
            }
            if last_title.as_deref() != Some(a.title.as_str()) {
                let _ = execute!(io::stdout(), SetTitle(terminal_title(&a.title)));
                last_title = Some(a.title.clone());
            }
            if a.started.elapsed() > Duration::from_millis(1450) {
                a.intro = false
            }
            if let Some(tasks) = &mut a.tasks {
                dirty |= tasks.poll(&a.b, a.motion);
            }
            if let Some(bash) = &mut a.bash {
                dirty |= bash.poll(&a.b);
            }
            if a.question.as_ref().is_some_and(|q| q.reply.is_closed()) {
                a.answer(String::new());
                dirty = true;
            }
            if a.toast
                .as_ref()
                .is_some_and(|(start, _)| start.elapsed() >= Duration::from_secs(2))
            {
                dirty = true;
                a.toast = None;
            }
            let feedback = a.motion && a.feedback.active(Instant::now());
            let limits = a.motion
                && a.quota
                    .as_ref()
                    .is_some_and(view::quota::Dashboard::animating);
            if dirty
                || feedback
                || limits
                || a.intro
                || a.task.is_some()
                || a.typing.as_ref().is_some_and(view::Typing::active)
            {
                terminal.draw(|f| {
                    view::render(f, &mut a);
                    a.overlay(f);
                })?;
                dirty = false
            }
            // Schedule one final frame even when the turn finishes during a transition.
            let wait = if feedback || a.typing.as_ref().is_some_and(view::Typing::active) {
                dirty = true;
                15
            } else if limits || a.intro {
                dirty = true;
                30
            } else if a.task.is_some() {
                45
            } else {
                150
            };
            if event::poll(Duration::from_millis(wait))? {
                let input = event::read()?;
                dirty |= !matches!(input, event::Event::Mouse(m) if m.kind == event::MouseEventKind::Moved);
                match input {
                    event::Event::Key(k) if k.kind != KeyEventKind::Release => {
                        a.intro = false;
                        if let Err(e) = a.key(k) {
                            a.note(format!("{e:#}"))
                        }
                    }
                    event::Event::Mouse(m) => a.mouse(m),
                    event::Event::Resize(..) => {
                        a.cell_aspect = view::usage::cell_aspect();
                        // draw() already autoresizes on the next frame.
                        repaint_at = Some(Instant::now() + Duration::from_millis(80));
                    }
                    event::Event::Paste(text) => {
                        if let Some(tasks) = &mut a.tasks {
                            tasks.paste(&text);
                            continue;
                        }
                        if a.quota.is_some() || a.bash.is_some() {
                            continue;
                        }
                        if let Some(e) = &mut a.editor {
                            if a.task.is_none() || e.live_paste() {
                                e.paste(&text);
                            }
                            continue;
                        }
                        if let Some(lib) = &mut a.library {
                            lib.paste(&text);
                            continue;
                        }
                        if a.preferences.is_some() {
                            continue;
                        }
                        a.intro = false;
                        a.insert(&text.replace("\r\n", "\n").replace('\r', "\n"))
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    })();
    if let Some(task) = a.task.take() {
        task.abort();
    }
    a.b.interrupt();
    drop(capture);
    ratatui::restore();
    result?;
    if a.reload {
        let mut c = Command::new(std::env::current_exe()?);
        if a.b.store.session(&a.b.session).is_ok() {
            c.args(["--resume", &a.b.session]);
        }
        if a.b.has_model() {
            c.args(["--model", &a.b.model]);
        }
        if a.b.yolo {
            c.arg("--yolo");
        }
        if a.reduced {
            c.arg("--no-motion");
        }
        c.status()?;
    }
    Ok(())
}
impl App {
    fn check_updates(&mut self, manual: bool) {
        if manual {
            self.panel("Updates", "Checking GitHub for a stable release…".into());
        }
        let store = self.b.store.clone();
        let (tx, rx) = oneshot::channel();
        self.update_check = Some(rx);
        tokio::spawn(async move {
            let _ = tx.send(store.latest_release(manual).await);
        });
    }

    fn poll_updates(&mut self) -> bool {
        use oneshot::error::TryRecvError;
        let Some(rx) = self.update_check.as_mut() else {
            return false;
        };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => Err(anyhow::anyhow!("Update check interrupted")),
            Ok(result) => result,
        };
        self.update_check = None;
        if let Ok(info) = &result {
            self.available_release = info.update_available.then(|| info.tag_name.clone());
        }
        if let Some((title, text)) = &mut self.panel
            && title == "Updates"
        {
            *text = match result {
                Ok(info) if info.update_available => {
                    let command = if cfg!(windows) {
                        "irm https://raw.githubusercontent.com/Nightmare99/ultron/main/scripts/install.ps1 | iex"
                    } else {
                        "curl -fsSL https://raw.githubusercontent.com/Nightmare99/ultron/main/scripts/install.sh | sh"
                    };
                    format!(
                        "Installed   v{}\nAvailable   {}\n\n{}\n\nQuit Ultron and run in your shell to update\n\n{command}",
                        info.installed, info.tag_name, info.url
                    )
                }
                Ok(info) => format!(
                    "Ultron v{} is up to date.\n\nLatest release   {}\n{}",
                    info.installed, info.tag_name, info.url
                ),
                Err(e) => format!(
                    "Could not check for updates. {e}\n\nhttps://github.com/Nightmare99/ultron/releases/latest"
                ),
            };
        }
        true
    }

    pub fn streaming_active(&self) -> bool {
        self.streaming
    }
    fn scroll_by(&mut self, up: bool, amount: usize) {
        self.typing = None;
        if let Some(q) = &mut self.question {
            let step = amount.min(q.page);
            q.offset = if up {
                q.offset.saturating_sub(step)
            } else {
                q.offset.saturating_add(step)
            };
            return;
        }
        if self.panel.is_none()
            && let Composer::Preview { offset, .. } = &mut self.composer
        {
            *offset = if up {
                offset.saturating_sub(amount)
            } else {
                offset.saturating_add(amount)
            };
            return;
        }
        let panel = self.panel.is_some();
        if up != panel {
            self.scroll = self.scroll.saturating_add(amount)
        } else {
            self.scroll = self.scroll.saturating_sub(amount)
        }
    }
    fn overlay(&mut self, f: &mut ratatui::Frame) {
        let area = f.area();
        if area.is_empty() {
            return;
        }
        if let Some(sel) = &self.selection {
            let text = view::selection(f, sel.start, sel.end, !sel.released, &self.copy);
            if sel.released {
                self.selection = None;
                if !text.is_empty() {
                    let cb = self
                        .clipboard
                        .take()
                        .or_else(|| arboard::Clipboard::new().ok());
                    self.clipboard = cb;
                    let message = if self
                        .clipboard
                        .as_mut()
                        .is_some_and(|c| c.set_text(&text).is_ok())
                    {
                        format!("Copied {} characters", text.chars().count())
                    } else {
                        "Clipboard unavailable".into()
                    };
                    self.toast = Some((Instant::now(), message));
                }
            }
        }
        if let Some((_, message)) = &self.toast {
            view::draw(
                f,
                0,
                area.height - 1,
                area.width,
                &format!(" {message:width$}", width = area.width as usize),
                view::accent(&self.b.settings),
            )
        }
    }
    fn mouse(&mut self, event: event::MouseEvent) {
        use event::MouseButton::Left;
        use event::MouseEventKind::*;
        let pt = (event.row, event.column);
        if let Some(bash) = &mut self.bash {
            match event.kind {
                Down(Left) if bash.click(event.column, event.row) => return,
                ScrollUp | ScrollDown => {
                    self.selection = None;
                    bash.wheel(event.kind == ScrollUp, event.column, event.row);
                    return;
                }
                _ => {}
            }
        }
        if let Some(tasks) = &mut self.tasks {
            match event.kind {
                Down(Left) if tasks.click(event.column, event.row) => return,
                ScrollUp | ScrollDown => {
                    self.selection = None;
                    tasks.wheel(event.kind == ScrollUp, event.column);
                    return;
                }
                _ => {}
            }
        }
        if let Some(q) = &mut self.quota {
            match event.kind {
                ScrollUp => q.key(K::Up, &self.b.store),
                ScrollDown => q.key(K::Down, &self.b.store),
                _ => {}
            }
            return;
        }
        match event.kind {
            Down(Left) => {
                if self.tasks.is_none()
                    && self.bash.is_none()
                    && self.composer.expanded()
                    && self.panel.is_none()
                    && self.preferences.is_none()
                    && self.library.is_none()
                    && self.editor.is_none()
                    && let Some(preview) = view::composer::tab_at(pt)
                {
                    if self.composer.preview() != preview {
                        self.composer.toggle();
                    }
                    self.selection = None;
                    return;
                }
                self.selection = Some(Selection {
                    start: pt,
                    end: pt,
                    released: false,
                });
                return;
            }
            Drag(Left) | Up(Left) => {
                if let Some(sel) = &mut self.selection {
                    sel.end = pt;
                    sel.released = matches!(event.kind, Up(Left));
                }
                return;
            }
            ScrollUp | ScrollDown => self.selection = None,
            _ => return,
        }
        let up = event.kind == ScrollUp;
        if let Some(editor) = &mut self.editor {
            editor.key(
                &mut self.b,
                KeyEvent::new(if up { K::Up } else { K::Down }, M::NONE),
                self.task.is_some(),
            );
        } else if let Some(lib) = &mut self.library {
            lib.key(&self.b, if up { K::Up } else { K::Down });
        } else if let Some(p) = &mut self.preferences {
            p.key(
                &mut self.b,
                if up { K::Up } else { K::Down },
                self.task.is_some(),
            );
        } else if let Some(q) = &mut self.question
            && let Some(c) = &q.choices
        {
            q.selected = if up {
                q.selected.saturating_sub(1)
            } else {
                (q.selected + 1).min(c.options.len() - 1 + usize::from(c.allow_other))
            };
        } else if !self.composer.preview()
            && !self.choices.is_empty()
            && self.question.is_none()
            && self.panel.is_none()
        {
            self.selected = if up {
                self.selected.saturating_sub(1)
            } else {
                (self.selected + 1).min(self.choices.len() - 1)
            };
        } else {
            self.scroll_by(up, 3)
        }
    }

    fn note(&mut self, s: String) {
        self.typing = None;
        self.log.push(("Ultron ·".into(), s));
        self.streaming = false
    }
    fn restore(&mut self, mut session: ultron_core::Session) {
        use ultron_core::Activity;
        self.title = std::mem::take(&mut session.name);
        self.log.clear();
        self.updates.clear();
        self.streaming = false;
        self.typing = None;
        self.scroll = 0;
        for item in session.into_activity() {
            match item {
                Activity::Message(label, body) => self.log.push((label, body)),
                Activity::Tool(name, args) => self.event(Event::Tool(name, args)),
                Activity::Result(name, text) => self.event(Event::Result(name, text)),
                Activity::Notification(level, body) => self.event(Event::Notification(level, body)),
                Activity::FileChange(update) => self.event(Event::FileChange(update)),
                Activity::Compacted { summarized, kept } => {
                    self.event(Event::Compaction(Compaction::Finished { summarized, kept }))
                }
                Activity::Interrupted => {
                    self.note("Turn ended early. Check the workspace before continuing.".into())
                }
            }
        }
        self.feedback = Default::default();
    }
    fn stream(&mut self, label: &str, delta: String) {
        if delta.is_empty() {
            return;
        }
        let continuing = self.streaming && self.log.last().is_some_and(|(last, _)| last == label);
        if continuing {
            self.log.last_mut().unwrap().1.push_str(&delta);
        } else {
            self.log.push((label.into(), delta));
        }
        if label == "Ultron"
            && self.motion
            && self.scroll == 0
            && self.panel.is_none()
            && self.question.is_none()
        {
            if !continuing {
                self.typing = Some(view::Typing::default());
            }
            if let Some(t) = &mut self.typing {
                t.push(continuing);
            }
        } else {
            self.typing = None;
        }
        self.streaming = true;
    }
    fn event(&mut self, e: Event) {
        if matches!(
            &e,
            Event::Question { .. }
                | Event::FileChange(_)
                | Event::Tool(..)
                | Event::Result(..)
                | Event::Notice(_)
                | Event::Notification(..)
                | Event::FollowUp(_)
                | Event::Done(Err(_))
        ) {
            self.typing = None;
        }
        match e {
            Event::FollowUp(text) => {
                self.pending.pop_front();
                self.streaming = false;
                self.log.push(("You".into(), text));
            }
            Event::Thinking(delta) => self.stream("Thinking", delta),
            Event::Text(delta) => self.stream("Ultron", delta),
            Event::FileChange(update) => {
                self.streaming = false;
                if self
                    .log
                    .last()
                    .is_some_and(|(n, _)| n.strip_prefix("› ") == Some(update.tool.as_str()))
                {
                    self.log.pop();
                }
                let snippet = update
                    .lines
                    .iter()
                    .map(|l| format!("{} {}", l.sign, l.text))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.updates.insert(self.log.len(), update);
                self.log
                    .push((self.updates[&self.log.len()].summary(), snippet));
            }
            Event::Tool(n, _) if todo_tool(&n) => self.streaming = false,
            Event::Result(n, out) if todo_tool(&n) => {
                self.streaming = false;
                // The generic result preview can be truncated. Re-read the
                // session plan if the full list did not fit in the event.
                if let Ok(items) =
                    serde_json::from_str(&out).or_else(|_| self.b.store.todos(&self.b.session))
                {
                    if self.motion {
                        self.feedback.plan(&self.todos, &items, Instant::now());
                    }
                    self.todos = items;
                    if self
                        .panel
                        .as_ref()
                        .is_some_and(|(title, _)| title == "TODOs")
                    {
                        let scroll = self.scroll;
                        self.show_todos();
                        self.scroll = scroll;
                    }
                }
            }
            Event::Result(n, out) => {
                self.streaming = false;
                self.log.push((format!("↳ {n}"), out))
            }
            Event::Tool(n, args) => {
                self.streaming = false;
                self.log.push((format!("› {n}"), args))
            }
            Event::Context(usage) => self.context = usage,
            Event::ModelUsage(row) => self.usage.record(row),
            Event::Usage(i, o) => {
                self.tokens += i + o;
                self.input_tokens += i;
            }
            Event::CacheUsage { read, written } => {
                self.cache_read += read;
                self.cache_written += written;
            }
            Event::Compaction(Compaction::Finished { summarized, kept }) => {
                self.compacting = None;
                self.note(format!(
                    "Context compacted · {summarized} messages summarized · {kept} kept"
                ));
            }
            Event::Compaction(phase) => {
                let since = self.compacting.map_or_else(Instant::now, |s| s.0);
                self.compacting = Some((since, phase));
            }
            Event::Notification(level, body) => {
                self.streaming = false;
                self.feedback.notice =
                    (self.motion && self.scroll == 0).then(|| (self.log.len(), Instant::now()));
                self.log.push((format!("Notification · {level:?}"), body));
            }
            Event::Notice(t) => {
                self.log.push(("Notification".into(), t));
                self.streaming = false;
            }
            Event::Question {
                prompt,
                approval,
                choices,
                reply,
            } => {
                self.streaming = false;
                let question = Question {
                    offset: 0,
                    page: 1,
                    prompt,
                    approval,
                    choices,
                    reply,
                    selected: 0,
                    checked: vec![],
                };
                self.panel = None;
                self.quota = None;
                self.tasks = None;
                self.bash = None;
                self.library = None;
                self.preferences = None;
                self.editor = None;
                self.scroll = 0;
                self.choices.clear();
                if self.question.is_some() {
                    self.queue.push_back(question)
                } else {
                    self.draft = (std::mem::take(&mut self.input), self.cursor, self.composer);
                    self.composer = Composer::Compact;
                    self.cursor = 0;
                    self.feedback.question = self.motion.then(Instant::now);
                    self.question = Some(question)
                }
            }
            Event::Done(result) => {
                self.compacting = None;
                self.task = None;
                self.accepting = false;
                let account_task = std::mem::take(&mut self.account_task);
                self.running_model = None;
                let mut pending = self.b.take_pending();
                pending.append(&mut self.deferred);
                self.pending.clear();
                let _ = self.refresh_context();
                self.streaming = false;
                match result {
                    Ok(t) => {
                        if let Some(body) = t.strip_prefix("MCP servers\n")
                            && self
                                .panel
                                .as_ref()
                                .is_some_and(|(title, _)| title == "MCP servers")
                        {
                            self.panel("MCP servers", body.into());
                        }
                        if account_task {
                            self.note(t);
                            if !self.b.has_model() {
                                self.editor = Some(Editor::models(&self.b));
                            }
                        }
                        if !pending.is_empty() {
                            self.launch(pending.join("\n\n"))
                        } else if let Some(goal) = self.loop_goal.clone() {
                            self.launch(goal)
                        }
                    }
                    Err(e) => {
                        self.loop_goal = None;
                        if !pending.is_empty() {
                            self.insert(&pending.join("\n\n"))
                        }
                        self.note(format!("{e:#}"))
                    }
                }
            }
        }
    }
    fn answer(&mut self, s: String) {
        if let Some(q) = self.question.take() {
            let _ = q.reply.send(s);
        }
        self.scroll = 0;
        self.question = self.queue.pop_front();
        self.feedback.question = (self.motion && self.question.is_some()).then(Instant::now);
        if self.question.is_none() {
            (self.input, self.cursor, self.composer) = std::mem::take(&mut self.draft);
        } else {
            self.set(String::new());
        }
    }
    fn launch(&mut self, text: String) {
        self.typing = None;
        self.account_task = super::login(&text).is_some() || text.starts_with("/refresh ");
        self.running_model = (!self.account_task).then(|| self.b.model.clone());
        self.accepting = !self.account_task && !text.starts_with('/');
        self.scroll = 0;
        self.elapsed = Instant::now();
        self.streaming = false;
        self.log.push(("You".into(), text.clone()));
        let previous = self.retiring.take();
        let image = if self.account_task {
            // Login instructions must be visible, including when setup was
            // opened from the Markdown preview. Keep the whole pending draft.
            self.composer = Composer::Compact;
            None
        } else {
            self.png.take()
        };
        let run = super::run(self.b.clone(), text, image, self.tx.clone());
        self.task = Some(tokio::spawn(async move {
            // Interrupted turns save a recovery record before releasing their
            // session lock. Keep the UI responsive while that finishes.
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            run.await;
        }));
    }
    pub fn switching(&self) -> bool {
        self.running_model
            .as_ref()
            .is_some_and(|name| name != &self.b.model)
    }
    fn model_changed(&mut self, old: String) {
        if self.b.model != old && self.task.is_some() {
            self.running_model.get_or_insert(old);
            let message = if self.switching() {
                format!("Next turn · {}", self.b.model)
            } else {
                format!("Staying on {}", self.b.model)
            };
            self.toast = Some((Instant::now(), message));
        }
    }
    fn refresh_context(&mut self) -> Result<()> {
        if self.task.is_some() {
            return Ok(());
        }
        let session = self.b.store.load_or_new(&self.b.session)?;
        self.context = self.b.context_usage(&session);
        self.title = session.name;
        Ok(())
    }
    fn record_input(&mut self, text: &str) -> Result<()> {
        self.b.store.remember_command(text)?;
        if self.history.last().is_none_or(|v| v != text) {
            self.history.push(text.into())
        }
        self.hist = self.history.len();
        self.unsent.clear();
        Ok(())
    }
    pub(crate) fn can_edit_queued(&self) -> bool {
        !self.pending.is_empty()
            && self.input.is_empty()
            && self.png.is_none()
            && self.question.is_none()
            && self.choices.is_empty()
    }
    fn edit_queued(&mut self) {
        // Messages deferred by a model switch always follow the active
        // model's queue. The visible queue can lag behind a FollowUp event.
        if let Some(text) = self.deferred.pop().or_else(|| self.b.pop_followup()) {
            self.pending.pop_back();
            self.hist = self
                .history
                .iter()
                .rposition(|s| s == &text)
                .unwrap_or(self.history.len());
            self.unsent.clear();
            self.set(text);
        }
    }
    fn recall(&mut self, up: bool, search: bool) {
        if self.hist == self.history.len() {
            self.unsent = self.input.clone();
        }
        if search {
            let query = self.unsent.to_lowercase();
            if let Some(i) = self.history[..self.hist]
                .iter()
                .rposition(|cmd| cmd.to_lowercase().contains(&query))
            {
                self.hist = i
            } else {
                return;
            }
        } else if up {
            self.hist = self.hist.saturating_sub(1);
        } else {
            self.hist = (self.hist + 1).min(self.history.len());
        }
        self.set(
            self.history
                .get(self.hist)
                .cloned()
                .unwrap_or_else(|| self.unsent.clone()),
        )
    }
    fn set(&mut self, s: String) {
        if self.composer.preview() {
            self.composer = Composer::Write;
        }
        self.input = s;
        self.clanker_sessions = None;
        self.skill_names = None;
        self.cursor = self.input.len();
        self.choices.clear();
        self.selected = 0;
    }
    fn insert(&mut self, s: &str) {
        if let Some(q) = &mut self.question
            && let Some(c) = &q.choices
        {
            if !c.allow_other {
                return;
            }
            q.selected = c.options.len();
        }
        if self.composer.preview() {
            self.composer = Composer::Write;
        }
        self.input.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.complete()
    }
    fn complete(&mut self) {
        self.selected = 0;
        self.choices.clear();
        if self.question.is_some()
            || !self.input.starts_with(['/', '$'])
            || self.input.contains('\n')
        {
            self.skill_names = None;
            return;
        }
        let (cmd, q) = self.input.split_once(' ').unwrap_or((&self.input, ""));
        if !self.input.contains(' ') {
            let prefix = cmd[1..].to_lowercase();
            if cmd.starts_with('/') {
                self.choices = COMMANDS
                    .iter()
                    .filter(|(n, _)| n.starts_with(&prefix))
                    .map(|(n, d)| (format!("/{n}"), d.to_string()))
                    .collect();
                return;
            }
            let skills = self.skill_names.get_or_insert_with(|| {
                self.b
                    .store
                    .catalog("skills")
                    .into_iter()
                    .map(|(name, entry)| (name, entry.description().to_owned()))
                    .collect()
            });
            self.choices.extend(
                skills
                    .iter()
                    .filter(|(name, _)| name.to_lowercase().starts_with(&prefix))
                    .map(|(name, description)| {
                        (format!("${name}"), format!("Skill · {description}"))
                    }),
            );
        } else {
            let opts: Vec<(String, String)> = match cmd {
                "/compact-model" => std::iter::once(("default".into(), "Follow chat model".into()))
                    .chain(
                        self.b
                            .models()
                            .into_iter()
                            .map(|m| (m, "Send history here for summaries".into())),
                    )
                    .collect(),
                "/model" => self
                    .b
                    .models()
                    .into_iter()
                    .map(|m| (m, String::new()))
                    .collect(),
                "/workflow" | "/agent" => {
                    if cmd != "/workflow" && q.contains(' ') {
                        return;
                    }
                    self.b
                        .store
                        .catalog(match cmd {
                            "/agent" => "agents",
                            _ => "workflows",
                        })
                        .into_iter()
                        .map(|(k, v)| (k, v.description().into()))
                        .collect()
                }
                "/resume" | "/restore" => self
                    .b
                    .store
                    .sessions()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(id, name)| {
                        (
                            name,
                            if id == self.b.session {
                                "current".into()
                            } else {
                                String::new()
                            },
                        )
                    })
                    .collect(),
                "/effort" if !self.b.has_model() => vec![],
                "/effort" => self
                    .b
                    .store
                    .efforts(self.b.target())
                    .into_iter()
                    .map(|v| (v, String::new()))
                    .collect(),
                "/import" if q.starts_with("clanker ") => {
                    let sessions = self
                        .clanker_sessions
                        .get_or_insert_with(|| self.b.store.imports("clanker").unwrap_or_default());
                    let filter = q["clanker ".len()..].trim().to_lowercase();
                    self.choices = sessions
                        .iter()
                        .filter(|(id, title)| {
                            id.to_lowercase().contains(&filter)
                                || title.to_lowercase().contains(&filter)
                        })
                        .map(|(id, title)| (format!("/import clanker {id}"), title.clone()))
                        .collect();
                    return;
                }
                "/theme" | "/import" => {
                    let words = match cmd {
                        "/theme" => "cyan glacier moss violet amber ember",

                        _ => "clanker codex claude copilot opencode",
                    };
                    words
                        .split_whitespace()
                        .map(|w| (w.into(), String::new()))
                        .collect()
                }
                _ => vec![],
            };
            self.choices = opts
                .into_iter()
                .filter(|(k, v)| {
                    format!("{k} {v}")
                        .to_lowercase()
                        .contains(&q.to_lowercase())
                })
                .map(|(k, v)| (format!("{cmd} {k}"), v))
                .collect();
        }
    }
    fn menu(&mut self, cmd: &str) {
        self.set(format!("{cmd} "));
        self.complete();
        if cmd == "/compact-model" {
            let value = self.b.settings.compaction_model.as_str();
            let name = if value.is_empty() { "default" } else { value };
            if let Some(i) = self
                .choices
                .iter()
                .position(|(s, _)| s == &format!("/compact-model {name}"))
            {
                self.selected = i;
                self.choices[i].1 = "current".into();
            }
        }
        if cmd == "/effort" {
            let current = self
                .b
                .settings
                .effort
                .get(&self.b.model)
                .map_or("default", String::as_str);
            if let Some(index) = self
                .choices
                .iter()
                .position(|(name, _)| name == &format!("/effort {current}"))
            {
                self.selected = index;
                self.choices[index].1 = "current".into();
            }
        }
        if self.choices.is_empty() {
            self.set(String::new());
            self.note(format!("No entries for {cmd}"))
        }
    }
    fn review(&mut self, index: Option<usize>) -> Result<()> {
        let changes = self.b.store.changes(&self.b.session)?;
        if changes.is_empty() {
            self.panel("Changes", String::new());
            return Ok(());
        }
        let last = changes.len() - 1;
        self.review = Some(Review {
            changes,
            index: index.unwrap_or(last).min(last),
            confirm: None,
        });
        self.show_review();
        Ok(())
    }
    fn undo_latest(&mut self, turn: bool) -> Result<()> {
        anyhow::ensure!(
            self.task.is_none() && !self.b.agents_running(),
            "Wait for active tasks before undoing edits"
        );
        let changes = self.b.store.changes(&self.b.session)?;
        let selected = changes.last().context("Nothing to undo")?;
        let index = changes.len() - 1;
        if !self.b.yolo
            && changes.iter().enumerate().any(|(i, c)| {
                c.path.is_absolute() && (i == index || turn && c.turn == selected.turn)
            })
        {
            self.review = Some(Review {
                changes,
                index,
                confirm: Some(turn),
            });
            self.show_review();
        } else {
            self.note(
                self.b
                    .store
                    .undo_at(&self.b.session, index, selected, turn)?,
            )
        }
        Ok(())
    }
    fn show_review(&mut self) {
        let r = self.review.as_ref().unwrap();
        let c = &r.changes[r.index];
        let hint = match r.confirm {
            Some(true) => "Press t again to undo this turn",
            Some(false) => "Press u again to undo this edit",
            None => "← → select   u undo edit   t undo turn",
        };
        let mut summary = String::new();
        if let Some(turn) = r.confirm {
            for (i, change) in r.changes.iter().enumerate() {
                if change.path.is_absolute() && (r.index == i || turn && change.turn == c.turn) {
                    summary.push_str(&format!("Outside workspace   {}\n", change.path.display()));
                }
            }
            if !summary.is_empty() {
                summary.push_str("Esc cancels\n\n");
            }
        }
        self.review_update = Some(c.review());
        self.panel = Some((
            format!("Changes   {} / {}    {hint}", r.index + 1, r.changes.len()),
            format!("{summary}Turn {}", c.turn),
        ));
        self.scroll = 0;
    }
    fn show_todos(&mut self) {
        let body = self
            .todos
            .iter()
            .map(|item| {
                let mark = match item.status.as_str() {
                    "completed" => "✓",
                    "in_progress" => "›",
                    _ => "○",
                };
                format!("{mark}  {}", item.content)
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.panel("TODOs", body);
    }
    fn panel(&mut self, title: &str, body: String) {
        self.review = None;
        self.review_update = None;
        self.scroll = 0;
        self.panel = Some((
            title.into(),
            if body.is_empty() {
                "Nothing here yet.".into()
            } else {
                body
            },
        ))
    }
    fn remember(&mut self, arg: &str) -> Result<()> {
        let (scope, text) = arg
            .strip_prefix("global ")
            .map_or(("workspace", arg), |s| ("global", s));
        let data = json!({"scope":scope,"text":text});
        let title = ultron_core::memory_title(&data);
        let id = self.b.store.memory("remember", data)?;
        self.event(Event::Tool("remember".into(), title));
        self.event(Event::Result(
            "remember".into(),
            format!("Saved to {scope} memory · {id}"),
        ));
        Ok(())
    }
    fn needs_model(&self, text: &str) -> bool {
        let (cmd, arg) = text.split_once(' ').unwrap_or((text, ""));
        match cmd {
            "/compact" => true,
            "/workflow" => !arg.is_empty(),
            "/loop" => !matches!(arg, "" | "off"),
            "/agent" => !arg.is_empty() && self.b.store.entry("agents", arg).is_err(),
            _ => !cmd.starts_with('/') && super::login(text).is_none(),
        }
    }
    fn live_command(text: &str) -> bool {
        let (cmd, arg) = text.split_once(' ').unwrap_or((text, ""));
        match cmd {
            "/tasks" | "/bash" | "/todos" | "/agents" | "/skills" | "/steer" | "/stop"
            | "/logs" | "/usage" | "/cost" | "/quota" | "/updates" | "/changes" | "/settings"
            | "/config" | "/help" | "/transcript" | "/memories" | "/theme" | "/motion"
            | "/history" => true,
            "/model" => arg.trim() != "add",
            "/models" | "/appearance" | "/effort" | "/resume" | "/restore" | "/agent"
            | "/workflow" | "/import" => arg.is_empty(),
            "/loop" => arg == "off",
            _ => false,
        }
    }
    fn command(&mut self, text: String) -> Result<()> {
        self.typing = None;
        let (cmd, arg) = text.split_once(' ').unwrap_or((&text, ""));
        let arg = arg.trim();
        let s = self.b.store.clone();
        match cmd {
            "/exit" | "/quit" | "/q" => self.quit = true,
            "/reload" => {
                self.quit = true;
                self.reload = true
            }
            "/clear" | "/new" => {
                self.title.clear();
                self.scroll = 0;
                self.b.reset(None)?;
                self.context = self.b.context_usage(&Default::default());
                self.updates.clear();
                self.log.clear();
                self.feedback = Default::default();
                self.todos.clear();
                self.usage = self.b.usage().unwrap_or_default();
                self.tokens = 0;
                self.input_tokens = 0;
                self.cache_read = 0;
                self.cache_written = 0;
                self.png = None
            }
            "/help" => {
                let commands = COMMANDS
                    .iter()
                    .map(|(k, v)| format!("/{k:<19} {v}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.panel(
                    "Keyboard",
                    format!("{}\n\n{commands}", include_str!("keys.txt")),
                )
            }

            "/updates" => self.check_updates(true),
            "/config" | "/settings" => self.preferences = Some(Default::default()),
            "/effort" if !self.b.has_model() => self.editor = Some(Editor::models(&self.b)),
            "/model" | "/models" if arg.is_empty() => self.editor = Some(Editor::models(&self.b)),
            "/model" if matches!(arg, "add" | "edit") => {
                let mut e = Editor::models(&self.b);
                e.edit(&self.b, arg == "add");
                self.editor = Some(e)
            }
            "/appearance" | "/theme" if arg.is_empty() => {
                self.editor = Some(Editor::appearance(&self.b))
            }
            "/restore" | "/resume" | "/effort" | "/workflow" | "/import" if arg.is_empty() => {
                self.menu(cmd)
            }
            "/compact-model" if arg.is_empty() => self.menu(cmd),
            "/compact-model" => {
                let mut settings = self.b.settings.clone();
                anyhow::ensure!(
                    arg == "default" || self.b.valid_model_choice(arg),
                    "Choose a configured model or provider:model"
                );
                settings.compaction_model = if arg == "default" {
                    String::new()
                } else {
                    arg.to_owned()
                };
                s.configure(&settings)?;
                self.b.settings = settings;
                self.note(if arg == "default" {
                    "Summaries follow the chat model".into()
                } else {
                    format!("Summaries will use {arg}")
                });
            }
            "/model" => {
                let old = self.b.model.clone();
                self.b.select_model(arg)?;
                self.model_changed(old);
                self.refresh_context()?;
                if self.task.is_none() {
                    self.note(format!("Using {arg}"));
                }
            }
            "/theme" => {
                anyhow::ensure!(view::color(arg).is_some(), "Choose a theme or #RRGGBB");
                self.b.settings.theme = arg.into();
                s.configure(&self.b.settings)?;
            }
            "/motion" => {
                anyhow::ensure!(!self.reduced, "Motion disabled for this session");
                self.motion = !self.motion;
                self.feedback = Default::default();
                self.b.settings.motion = self.motion;
                s.configure(&self.b.settings)?;
                self.note(format!("Motion {}", if self.motion { "on" } else { "off" }))
            }
            "/effort" => {
                anyhow::ensure!(
                    self.b
                        .store
                        .efforts(self.b.target())
                        .iter()
                        .any(|v| v == arg),
                    "Unsupported effort. Use /effort to see this model’s choices."
                );
                if arg == "default" {
                    self.b.settings.effort.remove(&self.b.model);
                } else {
                    self.b
                        .settings
                        .effort
                        .insert(self.b.model.clone(), arg.into());
                }
                s.configure(&self.b.settings)?;
                self.note(format!("Reasoning effort · {arg}"))
            }
            "/rename" if arg.is_empty() => self.set(format!("/rename {}", self.title)),
            "/rename" => {
                self.title = s.rename(&self.b.session, arg)?;
                self.note(format!("Saved as {}", self.title));
            }
            "/history" => {
                self.set(format!("/resume {arg}"));
                self.complete();
                if self.choices.is_empty() {
                    self.set(String::new());
                    self.note("No matching conversations".into())
                }
            }
            "/import" if !arg.contains(' ') => {
                let sessions = s.imports(arg)?;
                if sessions.is_empty() {
                    self.note("No sessions for this workspace".into())
                } else if arg == "clanker" {
                    self.set("/import clanker ".into());
                    self.clanker_sessions = Some(sessions);
                    self.complete();
                } else {
                    self.choices = sessions
                        .into_iter()
                        .map(|(k, t)| (format!("/import {arg} {k}"), t))
                        .collect();
                }
            }
            "/restore" | "/resume" | "/import" | "/fork" => {
                let session = if cmd == "/fork" {
                    s.fork(&self.b.session, (!arg.is_empty()).then_some(arg))?
                } else if cmd == "/import" {
                    let (source, key) = arg.split_once(' ').context("Choose an import source")?;
                    s.import(source, key.trim())?
                } else {
                    s.session(arg)?
                };
                self.b.reset(Some(session.id.clone()))?;
                self.context = self.b.context_usage(&session);
                self.restore(session);
                if cmd == "/fork" {
                    self.toast = Some((Instant::now(), format!("Forked · {}", self.title)));
                }
                self.todos = s.todos(&self.b.session).unwrap_or_default();
                self.usage = self.b.usage().unwrap_or_default();
                self.tokens = 0;
                self.input_tokens = 0;
                self.cache_read = 0;
                self.cache_written = 0;
            }
            "/memories" => self.panel("Memories", s.memories(arg)?),
            "/revise" => {
                let (key, text) = arg.split_once(' ').context("Usage /revise ID new text")?;
                self.note(s.memory("revise_memory", json!({"id":key,"text":text}))?)
            }
            "/remember" if !arg.is_empty() => self.remember(arg)?,
            "/forget" => self.note(s.memory("forget", json!({"id":arg}))?),
            "/changes" => self.review(None)?,
            "/undo" => self.undo_latest(arg == "turn")?,
            "/skills" | "/agents" => {
                self.library = Some(library::Library::new(&self.b, cmd == "/agents", arg))
            }
            "/todos" => self.show_todos(),
            "/tasks" => self.tasks = Some(view::tasks::Monitor::open(&self.b)),
            "/bash" => self.bash = Some(view::bash::Monitor::open(&self.b)),
            "/stop" => {
                self.b.stop_agent(arg)?;
                self.note(format!("Stopped {arg}"))
            }
            "/steer" => {
                let (key, message) = arg.split_once(' ').context("Usage /steer ID text")?;
                self.b.steer(key, message)?;
                self.note(format!("Follow-up queued for {key}"))
            }
            "/mcp" => {
                let b = self.b.clone();
                let tx = self.tx.clone();
                self.panel("MCP servers", "Checking connections…".into());
                self.task = Some(tokio::spawn(async move {
                    let result = b.mcp_status().await;
                    let _ = tx.send(Event::Done(Ok(format!("MCP servers\n{result}"))));
                }))
            }

            "/quota" => self.quota = Some(view::quota::Dashboard::open(&self.b)),
            "/usage" | "/cost" => {
                self.usage_metric = view::usage::Metric::initial(&self.usage.total());
                self.panel("Usage", String::new());
            }
            "/logs" => self.panel("Logs", self.b.filtered_logs(arg)?),
            "/transcript" => {
                self.activity = Default::default();
                self.panel("Activity", String::new());
            }
            "/agent" => {
                if self.png.is_some() {
                    bail!("Agent tasks accept text only. Remove the attachment first.")
                }
                if arg.is_empty() {
                    self.library = Some(library::Library::new(&self.b, true, ""));
                } else if s.entry("agents", arg).is_ok() {
                    self.set(format!("{cmd} {arg} "));
                } else {
                    s.invocation("agents", arg)?;
                    self.launch(text);
                }
            }
            "/workflow" => {
                let e = s.entry("workflows", arg)?;
                self.launch(format!("Execute this workflow in order:\n{}", e.text))
            }
            "/loop" if arg == "off" => self.loop_goal = None,
            "/loop" if arg.is_empty() => {
                self.set("/loop ".into());
            }
            "/loop" if !arg.is_empty() => {
                self.loop_goal = Some(arg.into());
                self.launch(arg.into())
            }
            "/refresh" => self.launch(format!(
                "/refresh {}",
                if arg.is_empty() { "chatgpt" } else { arg }
            )),
            "/compact" => self.launch(text),
            _ if super::login(cmd).is_some() || !cmd.starts_with('/') => self.launch(text),
            _ => bail!("Unknown or incomplete command. Try /help"),
        }
        Ok(())
    }
    fn paste(&mut self) -> Result<()> {
        let mut clip = arboard::Clipboard::new()?;
        if let Ok(img) = clip.get_image() {
            use image::ImageEncoder;
            let mut bytes = vec![];
            image::codecs::png::PngEncoder::new(&mut bytes).write_image(
                &img.bytes,
                img.width as u32,
                img.height as u32,
                image::ExtendedColorType::Rgba8,
            )?;
            self.png = Some(bytes);
        } else {
            self.insert(&clip.get_text()?)
        }
        Ok(())
    }
    fn interrupt(&mut self) {
        self.feedback = Default::default();
        self.quota = None;
        self.tasks = None;
        self.bash = None;
        self.running_model = None;
        self.typing = None;
        let running = self.task.is_some() || self.question.is_some();
        if let Some(task) = self.task.take() {
            task.abort();
            self.retiring = Some(task);
        }
        let background = self.b.interrupt();
        if !running && !background {
            self.set(String::new());
            self.png = None;
            return;
        }
        // A cancelled producer can still have queued a question or Done.
        // Never deliver those events to a fresh prompt.
        (self.tx, self.rx) = channel();
        self.compacting = None;
        self.pending.clear();
        self.accepting = false;
        self.account_task = false;
        self.loop_goal = None;
        self.panel = None;
        self.review = None;
        self.review_update = None;
        self.library = None;
        self.editor = None;
        self.preferences = None;
        self.scroll = 0;
        self.queue.clear();
        self.choices.clear();
        if self.question.take().is_some() {
            (self.input, self.cursor, self.composer) = std::mem::take(&mut self.draft);
        }
        if self.composer.preview() {
            self.composer = Composer::Write;
        }
        if !self.deferred.is_empty() {
            let queued = std::mem::take(&mut self.deferred).join("\n\n");
            self.insert(&queued);
        }
        self.note("Interrupted".into());
    }

    fn key(&mut self, k: KeyEvent) -> Result<()> {
        let ctrl = k.modifiers.intersects(M::CONTROL | M::SUPER);
        let alt = k.modifiers.contains(M::ALT);
        if k.modifiers.contains(M::CONTROL) && k.code == K::Char('c') {
            self.interrupt();
            return Ok(());
        }
        if k.code == K::End {
            self.typing = None;
        }
        if ctrl && matches!(k.code, K::Char('d' | 'q')) {
            self.quit = true;
            return Ok(());
        }
        if self.question.is_some() && matches!(k.code, K::F(_)) {
            return Ok(());
        }
        if let Some(bash) = &mut self.bash {
            if !ctrl && bash.key(k.code, &self.b) {
                self.bash = None;
            }
            return Ok(());
        }
        if let Some(tasks) = &mut self.tasks {
            if tasks.empty() && k.code == K::Enter {
                self.tasks = None;
                self.library = Some(library::Library::new(&self.b, true, ""));
            } else if !ctrl && tasks.key(k.code, &self.b) {
                self.tasks = None;
            }
            return Ok(());
        }
        if let Some(limits) = &mut self.quota {
            match k.code {
                K::Esc | K::F(10) => self.quota = None,
                K::F(8) => {
                    self.quota = None;
                    self.preferences = Some(config::Preferences::accounts());
                }
                key => limits.key(key, &self.b.store),
            }
            return Ok(());
        }
        if k.code == K::F(10) && self.editor.is_none() && self.library.is_none() {
            self.quota = Some(view::quota::Dashboard::open(&self.b));
            return Ok(());
        }
        if k.code == K::F(12)
            && self.editor.is_none()
            && self.library.is_none()
            && self.preferences.is_none()
        {
            self.bash = Some(view::bash::Monitor::open(&self.b));
            return Ok(());
        }
        if let Some(q) = &mut self.question
            && let Some(c) = &q.choices
        {
            let count = c.options.len() + usize::from(c.allow_other);
            match k.code {
                K::Char('y' | 'Y' | 'n' | 'N') if q.approval => {
                    q.selected = usize::from(matches!(k.code, K::Char('y' | 'Y')));
                }
                K::Esc => {
                    if c.allow_cancel {
                        self.answer(String::new())
                    }
                }
                K::Up | K::Down | K::Tab => {
                    q.selected = (q.selected + if k.code == K::Up { count - 1 } else { 1 }) % count;
                }
                K::Char(' ') if c.multi_select && q.selected < c.options.len() => {
                    if let Some(pos) = q.checked.iter().position(|&i| i == q.selected) {
                        q.checked.remove(pos);
                    } else {
                        q.checked.push(q.selected)
                    }
                }
                K::Enter => {
                    let mut picked: Vec<_> =
                        q.checked.iter().map(|&i| c.options[i].clone()).collect();
                    if q.selected == c.options.len() {
                        if self.input.trim().is_empty() {
                            return Ok(());
                        }
                        picked.push(self.input.trim().into());
                    } else if picked.is_empty() {
                        picked.push(c.options[q.selected].clone())
                    }
                    self.answer(picked.join(", "));
                }
                K::PageUp | K::PageDown => self.scroll_by(k.code == K::PageUp, 8),
                K::Char(ch) if !ctrl && c.allow_other => {
                    q.selected = c.options.len();
                    self.insert(&ch.to_string())
                }
                _ if c.allow_other && q.selected == c.options.len() => {
                    return self.edit_input(k, ctrl, alt);
                }
                _ => {}
            }
            return Ok(());
        }
        self.edit_input(k, ctrl, alt)
    }
    fn edit_input(&mut self, mut k: KeyEvent, ctrl: bool, alt: bool) -> Result<()> {
        if let Some(e) = &mut self.editor {
            let old = self.b.model.clone();
            match e.key(&mut self.b, k, self.task.is_some()) {
                Action::Close => self.editor = None,
                Action::Changed => {
                    self.editor = None;
                    self.model_changed(old);
                    self.refresh_context()?;
                    self.motion = self.b.settings.motion && !self.reduced;
                    self.feedback = Default::default();
                    self.logo = view::load_logo(&self.b.settings.logo).ok();
                    self.intro = self.task.is_none()
                        && self.preferences.is_none()
                        && self.motion
                        && self.log.is_empty();
                    self.started = Instant::now();
                }
                Action::Launch(command) => {
                    self.editor = None;
                    self.preferences = None;
                    self.launch(command)
                }
                Action::Stay => {}
            }
            return Ok(());
        }
        if let Some(lib) = &mut self.library {
            match lib.key(&self.b, k.code) {
                library::Action::Close => self.library = None,
                library::Action::Stay => {}
                library::Action::Use(prefix) => {
                    self.library = None;
                    if self.task.is_none() {
                        let draft = if self.input.starts_with(['/', '$']) {
                            String::new()
                        } else {
                            self.input.clone()
                        };
                        self.set(prefix + &draft);
                    } else {
                        self.note("Finish the current turn before starting another.".into())
                    }
                }
            }
            return Ok(());
        }
        if k.code == K::F(9)
            && self.question.is_none()
            && self.panel.is_none()
            && self.preferences.is_none()
        {
            self.library = Some(library::Library::new(&self.b, false, ""));
            return Ok(());
        }
        if let Some(p) = &mut self.preferences {
            match p.key(&mut self.b, k.code, self.task.is_some()) {
                config::Action::Stay => {}
                config::Action::Edit(editor) => self.editor = Some(editor),
                config::Action::Close => {
                    self.preferences = None;
                    self.refresh_context()?;
                }
                config::Action::Launch(cmd) => {
                    self.preferences = None;
                    self.launch(cmd);
                }
            }
            return Ok(());
        }
        if k.code == K::F(8) && self.question.is_none() {
            self.preferences = Some(Default::default());
            return Ok(());
        }
        if k.code == K::F(7) && self.question.is_none() {
            self.editor = Some(Editor::models(&self.b));
            return Ok(());
        }
        if self.panel.is_none() && self.composer.expanded() {
            // A line feed is Ctrl+J in raw mode. Some terminals send it
            // for Ctrl+Enter. Keep plain Enter as newline in Write.
            if ctrl && matches!(k.code, K::Char('j' | '\n' | '\r')) {
                k.code = K::Enter;
            }
            if k.code == K::BackTab
                || k.code == K::Tab && (self.composer.preview() || self.choices.is_empty())
            {
                self.composer.toggle();
                return Ok(());
            }
            if let Composer::Preview {
                ref mut offset,
                page,
            } = self.composer
                && !matches!(k.code, K::F(_))
                && !(ctrl && matches!(k.code, K::Enter | K::Char('v')))
            {
                match k.code {
                    K::Home => *offset = 0,
                    K::End => *offset = usize::MAX,
                    K::Up | K::PageUp => {
                        *offset = offset.saturating_sub(if k.code == K::Up { 1 } else { page })
                    }
                    K::Down | K::PageDown => {
                        *offset = offset.saturating_add(if k.code == K::Down { 1 } else { page })
                    }
                    K::Esc => self.composer = Composer::Write,
                    _ => {}
                }
                return Ok(());
            }
        }
        if matches!(k.code, K::PageDown | K::PageUp) {
            let step = if self
                .panel
                .as_ref()
                .is_some_and(|(title, _)| title == "Activity")
            {
                self.activity.page.saturating_sub(1).max(1)
            } else {
                8
            };
            self.scroll_by(k.code == K::PageUp, step);
            return Ok(());
        }
        if let Some(r) = &mut self.review
            && self.panel.is_some()
        {
            match k.code {
                K::Left | K::Right => {
                    r.index = if k.code == K::Left {
                        r.index.saturating_sub(1)
                    } else {
                        (r.index + 1).min(r.changes.len() - 1)
                    };
                    r.confirm = None;
                    self.show_review();
                    return Ok(());
                }
                K::Char('u' | 't') => {
                    let turn = k.code == K::Char('t');
                    if self.task.is_some() || self.b.agents_running() {
                        self.panel(
                            "Changes",
                            "Wait for active tasks before undoing edits.".into(),
                        );
                    } else if r.confirm == Some(turn) {
                        let index = r.index;
                        match self
                            .b
                            .store
                            .undo_at(&self.b.session, index, &r.changes[index], turn)
                        {
                            Ok(note) => {
                                self.note(note);
                                self.review(Some(index))?;
                            }
                            Err(e) => self.panel("Cannot undo", e.to_string()),
                        }
                    } else {
                        r.confirm = Some(turn);
                        self.show_review();
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        if let Some((title, _)) = &self.panel {
            match k.code {
                K::Tab | K::BackTab | K::Left | K::Right if title == "Usage" => {
                    self.usage_metric
                        .cycle(matches!(k.code, K::BackTab | K::Left));
                }
                K::Tab | K::BackTab if title == "Activity" => {
                    self.activity.oldest_first = !self.activity.oldest_first;
                    self.scroll = 0;
                }
                K::Home => self.scroll = 0,
                K::End => self.scroll = usize::MAX,
                K::Down => self.scroll = self.scroll.saturating_add(1),
                K::Up => self.scroll = self.scroll.saturating_sub(1),
                _ => {
                    self.review = None;
                    self.review_update = None;
                    self.activity = Default::default();
                    self.panel = None;
                    self.scroll = 0
                }
            }
            return Ok(());
        }
        if k.code == K::Esc
            && self.question.is_none()
            && self.choices.is_empty()
            && !self.composer.expanded()
        {
            if self.task.is_some() {
                self.interrupt();
            } else {
                self.set(String::new());
                self.png = None;
            }
            return Ok(());
        }
        match k.code {
            K::Esc => {
                if self.question.is_some() {
                    self.answer(String::new())
                } else {
                    self.choices.clear();
                    self.composer = Composer::Compact
                }
            }
            K::Char('v') if ctrl => self.paste()?,
            K::Char('u') if ctrl => self.set(String::new()),
            K::Char('a') if ctrl => self.cursor = 0,
            K::Char('e') if ctrl => self.cursor = self.input.len(),
            K::Char(c) if !ctrl => self.insert(&c.to_string()),
            K::Left if self.cursor > 0 => {
                self.cursor = self.input.floor_char_boundary(self.cursor - 1)
            }
            K::Right if self.cursor < self.input.len() => {
                self.cursor = self.input.ceil_char_boundary(self.cursor + 1)
            }
            K::Home => self.cursor = 0,
            K::End => self.cursor = self.input.len(),
            K::Backspace if self.cursor > 0 => {
                let prev = self.input.floor_char_boundary(self.cursor - 1);
                self.input.drain(prev..self.cursor);
                self.cursor = prev;
                self.complete()
            }
            K::Delete if self.cursor < self.input.len() => {
                self.input.remove(self.cursor);
                self.complete()
            }
            K::Up if ctrl && self.question.is_none() => self.composer = Composer::Write,
            K::Char('r') if ctrl && self.question.is_none() => self.recall(true, true),
            K::Up if k.modifiers.is_empty() && self.can_edit_queued() => self.edit_queued(),
            K::Up | K::Down if self.composer.expanded() && self.choices.is_empty() && !alt => {
                let before = &self.input[..self.cursor];
                let row_start = before.rfind('\n').map_or(0, |i| i + 1);
                let column = before[row_start..].chars().count();
                let target = if k.code == K::Up {
                    if row_start == 0 {
                        return Ok(());
                    }
                    before[..row_start - 1].rfind('\n').map_or(0, |i| i + 1)
                } else {
                    let Some(next) = self.input[self.cursor..].find('\n') else {
                        return Ok(());
                    };
                    self.cursor + next + 1
                };
                self.cursor = target
                    + self.input[target..]
                        .split('\n')
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(column)
                        .map(char::len_utf8)
                        .sum::<usize>();
            }
            K::Up | K::Down if !alt && !self.choices.is_empty() => {
                let count = self.choices.len();
                self.selected =
                    (self.selected + if k.code == K::Up { count - 1 } else { 1 }) % count
            }
            K::Up | K::Down if self.question.is_none() => self.recall(k.code == K::Up, false),
            K::Tab if !self.choices.is_empty() => {
                let choice = self.choices[self.selected].0.clone();
                self.set(format!("{choice} "));
                self.complete()
            }
            K::Tab => self.complete(),
            K::Enter
                if alt || k.modifiers.contains(M::SHIFT) || self.composer.expanded() && !ctrl =>
            {
                self.insert("\n")
            }
            K::Enter => {
                if self.question.is_some() {
                    self.answer(self.input.clone());
                    return Ok(());
                }
                let mut text = self.input.trim().to_string();
                if !self.composer.expanded()
                    && let Some((choice, _)) = self.choices.get(self.selected)
                    && (text.starts_with('$') || !self.choices.iter().any(|(c, _)| c == &text))
                    && (!text.contains(' ')
                        || self.input.ends_with(' ')
                        || !self.input.starts_with("/model ")
                            && !self.input.starts_with("/compact-model "))
                {
                    text = choice.clone()
                }
                if self.task.is_some() {
                    if text.is_empty() {
                        return Ok(());
                    }
                    if self.accepting && !text.starts_with(['/', '$']) && self.png.is_none() {
                        self.record_input(&text)?;
                        self.pending.push_back(text.clone());
                        // Follow-ups submitted after switching must not enter
                        // a tool round on the old provider.
                        if self.switching() || !self.deferred.is_empty() {
                            self.deferred.push(text);
                        } else {
                            self.b.queue_followup(text);
                        }
                        self.set(String::new());
                        self.composer = Composer::Compact;
                        return Ok(());
                    }
                    if !Self::live_command(&text) {
                        let message = if text.split_whitespace().next() == Some("/fork") {
                            "Finish or interrupt the turn before forking"
                        } else {
                            "Run active · Ctrl+C to interrupt"
                        };
                        self.toast = Some((Instant::now(), message.into()));
                        return Ok(());
                    }
                }
                if !self.b.has_model() && self.needs_model(&text) {
                    // Keep the original input, cursor, composer and attachment.
                    // The user decides when to send after selecting a provider.
                    self.editor = Some(Editor::models(&self.b));
                    return Ok(());
                }
                if text.is_empty() {
                    return Ok(());
                }
                self.set(String::new());
                self.composer = Composer::Compact;
                self.record_input(&text)?;
                self.command(text)?
            }
            K::F(5) => {
                self.composer = if self.composer.expanded() {
                    Composer::Compact
                } else {
                    Composer::Write
                }
            }
            K::F(i @ 1..=6) => self.command(
                [
                    "",
                    "/help",
                    "/tasks",
                    "/transcript",
                    "/changes",
                    "",
                    "/memories",
                ][i as usize]
                    .into(),
            )?,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, App) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().into(), tmp.path().join("profile")).unwrap();
        let mut backend = Backend::open(store).unwrap();
        backend.model.clear(); // Tests opt in explicitly, regardless of ULTRON_MODEL.
        let a = build_app(backend, true).unwrap();
        (tmp, a)
    }
    #[test]
    fn legacy_recovery_notes_never_render_as_assistant_markdown() {
        let (_dir, mut a) = fixture();
        let mut session = a.b.store.load_or_new(&a.b.session).unwrap();
        let recovery = "Turn interrupted or failed. Check the workspace before continuing.\nStarted execute_shell grep '[0-9]+' *.log\n… truncated\nReturned execute_shell exit 0";
        session.name = "Recovered".into();
        session.transcript = vec![
            ("You".into(), "Run **checks**".into()),
            ("Ultron".into(), recovery.into()),
        ];
        a.b.store.save(&session).unwrap();
        a.command("/resume Recovered".into()).unwrap();
        for key in [None, Some(K::F(3))] {
            if let Some(key) = key {
                press(&mut a, key);
            }
            let text = screen(&mut a, 42, 24);
            assert!(
                text.contains("Run checks") && text.contains("Turn ended early"),
                "{text}"
            );
            assert!(
                !text.contains("execute_shell") && !text.contains("truncated"),
                "{text}"
            );
        }
        assert_eq!(
            a.b.store.session("Recovered").unwrap().transcript,
            session.transcript
        );
    }

    #[test]
    fn resume_rebuilds_file_previews_and_markdown_without_replaying_actions() {
        let (_dir, mut a) = fixture();
        let session = serde_json::from_value(json!({
            "id":a.b.session, "name":"Report", "model":"", "history":[], "updated":0,
            "transcript":[["You", "Create **report**"], ["Ultron", "## Finished"]],
            "activity":[
                [1, {"Tool":["write_file", "report.txt"]}],
                [1, {"FileChange":{"tool":"write_file", "action":"Created", "path":"report.txt",
                    "added":1, "removed":0, "omitted":0, "preview":false,
                    "lines":[{"number":1,"sign":"+","text":"sample","new_hunk":false}]}}],
                [1, {"Notification":["Success","**Saved**"]}]
            ]
        }))
        .unwrap();
        a.b.store.save(&session).unwrap();
        let mut startup = build_app(a.b.clone(), true).unwrap();
        a.command("/new".into()).unwrap();
        a.command("/resume Report".into()).unwrap();
        assert_eq!(startup.log, a.log);
        assert_eq!(a.log.len(), 4);
        assert_eq!(a.updates[&1].path, "report.txt");
        assert!(!a.b.store.root.join("report.txt").exists());
        for app in [&mut startup, &mut a] {
            let text = screen(app, 78, 32);
            assert!(
                text.contains("Create report")
                    && text.contains("sample")
                    && text.contains("Saved")
                    && text.contains("Finished"),
                "{text}"
            );
            assert!(!text.contains("**") && !text.contains("##") && !text.contains("write_file"));
        }
    }

    #[test]
    fn import_clanker_filters_titles_and_opens_the_selected_copy() {
        let (_tmp, mut a) = fixture();
        let dir = a.b.store.root.join(".clanker/conversations");
        std::fs::create_dir_all(&dir).unwrap();
        for (id, title) in [("abcd1234", "Cache review"), ("abcd5678", "Parser review")] {
            std::fs::write(dir.join(format!("{id}.json")),json!({"title":title, "messages":[{"type":"human","content":"request"},{"type":"ai","content":title}]}).to_string()).unwrap();
        }
        a.insert("/import clan");
        press(&mut a, K::Enter);
        assert_eq!(a.input, "/import clanker ");
        assert_eq!(a.choices.len(), 2);
        a.insert("PARSE");
        assert_eq!(
            a.choices,
            vec![("/import clanker abcd5678".into(), "Parser review".into())]
        );
        a.tokens = 300;
        a.scroll = 5;
        press(&mut a, K::Enter);
        assert_eq!(a.title, "Parser review");
        assert_eq!(a.log[1].1, "Parser review");
        assert_eq!((a.tokens, a.scroll), (0, 0));
        assert!(a.task.is_none());
        assert_eq!(a.b.store.session(&a.title).unwrap().id, a.b.session);
        a.insert("/import clanker abcd1234");
        press(&mut a, K::Enter);
        assert_eq!(a.title, "Cache review");
    }
    #[test]
    fn terminal_title_never_embeds_control_sequences() {
        assert_eq!(terminal_title(""), "Ultron");
        assert_eq!(terminal_title("API review 界"), "API review 界 · Ultron");
        let title = terminal_title("a\x07\x1b]0;injected\u{9c}\n\r\t");
        assert!(!title.chars().any(char::is_control));
        assert!(terminal_title(&"x".repeat(200)).len() < 120);
    }

    #[test]
    fn fork_switches_to_an_independent_session_and_resets_approvals() {
        let (_dir, mut a) = fixture();
        let mut source = a.b.store.load_or_new(&a.b.session).unwrap();
        source.transcript = vec![("You".into(), "Original".into())];
        a.b.store.save(&source).unwrap();
        a.insert("/for");
        press(&mut a, K::Enter);
        assert_ne!(source.id, a.b.session);
        assert_eq!(a.title, "Fork of Original");
        assert_eq!(a.log, source.transcript);
        assert!(a.task.is_none());
        assert!(!a.b.shell_approved());
        let copy = a.b.session.clone();
        assert!(a.command("/fork Original".into()).is_err());
        assert_eq!(a.b.session, copy);
        a.command("/resume Original".into()).unwrap();
        assert_eq!(a.b.session, source.id);
        a.command("/fork Other plan".into()).unwrap();
        assert_eq!(a.title, "Other plan");
    }
    #[test]
    fn skill_shortcuts_complete_without_consuming_the_task() {
        let (_tmp, mut a) = fixture();
        let dir = a.b.store.root.join(".ultron/skills/test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: model\n---\nTest").unwrap();
        a.insert("/");
        assert!(
            a.choices
                .iter()
                .all(|(n, _)| n != "/skill-creation" && n != "/skill")
        );
        assert!(a.choices.iter().any(|(n, _)| n == "/skills"));
        assert!(a.command("/skill-creation test".into()).is_err());
        a.set(String::new());
        a.insert("$");
        assert!(a.choices.iter().all(|(n, _)| n.starts_with('$')));
        let second = a.choices[1].0.clone();
        press(&mut a, K::Down);
        press(&mut a, K::Tab);
        assert_eq!(a.input, format!("{second} "));
        a.set(String::new());
        a.insert("$skill-creat");
        press(&mut a, K::Tab);
        assert_eq!(a.input, "$skill-creation ");
        a.insert("build something");
        assert!(a.choices.is_empty());
        assert_eq!(a.input, "$skill-creation build something");
        a.set(String::new());
        a.insert("/model");
        assert_eq!(a.choices.iter().filter(|(n, _)| n == "/model").count(), 1);
        a.set(String::new());
        a.insert("$model");
        assert!(a.choices.iter().any(|(n, _)| n == "$model"));
    }
    #[test]
    fn library_previews_filter_and_prepares_a_task_without_running_it() {
        let (_tmp, mut a) = fixture();
        a.set("build a checker".into());
        press(&mut a, K::F(9));
        a.library.as_mut().unwrap().paste("skill-creation");
        press(&mut a, K::Right);
        for (w, h) in [(22, 7), (40, 14), (105, 27)] {
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| view::render(f, &mut a)).unwrap();
        }
        press(&mut a, K::Enter);
        assert_eq!(a.input, "$skill-creation build a checker");
        assert!(a.task.is_none());
        a.command("/agents".into()).unwrap();
        a.library.as_mut().unwrap().paste("reviewer");
        press(&mut a, K::Enter);
        assert_eq!(a.input, "/agent reviewer ");
        press(&mut a, K::F(2));
        assert!(a.tasks.as_ref().unwrap().empty());
        press(&mut a, K::Enter);
        assert!(a.tasks.is_none() && a.library.is_some());
        press(&mut a, K::Esc);
        assert_eq!(a.input, "/agent reviewer ");
    }
    #[test]
    fn update_notice_is_independent_of_chat_and_settings_control_startup_checks() {
        let (_dir, mut a) = fixture();
        a.insert("keep my draft");
        let (tx, rx) = oneshot::channel();
        a.update_check = Some(rx);
        assert!(!a.poll_updates());
        tx.send(Ok(ultron_core::Release {
            installed: "1.0.0",
            tag_name: "v1.1.0".into(),
            url: String::new(),
            update_available: true,
        }))
        .unwrap();
        assert!(a.poll_updates());
        assert!(screen(&mut a, 70, 21).contains("v1.1.0 available"));
        assert!(a.log.is_empty() && a.panel.is_none());
        press(&mut a, K::F(8));
        press(&mut a, K::End);
        press(&mut a, K::Up);
        press(&mut a, K::Enter);
        press(&mut a, K::Esc);
        assert!(!a.b.store.settings().unwrap().check_updates);
        assert!(!screen(&mut a, 70, 21).contains("v1.1.0"));
        assert_eq!(a.input, "keep my draft");
    }

    #[test]
    fn native_settings_save_discard_toggle_and_disconnect() {
        let (_dir, mut a) = fixture();
        press(&mut a, K::F(8));
        for (w, h) in [(22, 7), (46, 14), (92, 30)] {
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| view::render(f, &mut a)).unwrap();
        }
        for _ in 0..3 {
            press(&mut a, K::Down)
        }
        press(&mut a, K::Enter);
        press(&mut a, K::Backspace);
        press(&mut a, K::Esc);
        assert_eq!(a.b.settings.max_turns, 80);
        press(&mut a, K::Enter);
        press(&mut a, K::Backspace);
        press(&mut a, K::Enter);
        assert_eq!(a.b.store.settings().unwrap().max_turns, 8);
        for _ in 0..2 {
            press(&mut a, K::Down)
        }
        press(&mut a, K::Enter);
        press(&mut a, K::Char(' '));
        assert_eq!(a.b.store.settings().unwrap().disabled_tools.len(), 1);
        press(&mut a, K::Esc);
        press(&mut a, K::Home);
        press(&mut a, K::Down);
        press(&mut a, K::Enter);
        let path = a.b.store.home.join("chatgpt.json");
        std::fs::write(&path, "{}").unwrap();
        press(&mut a, K::Char('d'));
        press(&mut a, K::Esc);
        assert!(path.exists());
        press(&mut a, K::Char('d'));
        press(&mut a, K::Char('y'));
        assert!(!path.exists());
    }
    #[test]
    fn undo_turn_requires_confirmation_for_external_changes_even_if_latest_edit_is_local() {
        use std::fs;
        let (_dir, mut app) = fixture();
        let other = tempfile::tempdir().unwrap();
        let outside = other.path().canonicalize().unwrap().join("demo.txt");
        let inside = app.b.store.root.join("local.txt");
        for path in [&outside, &inside] {
            fs::write(path, "after").unwrap();
        }
        let edits = json!([
            {"turn":"demo","path":outside,"before":"before","after":"after"},
            {"turn":"demo","path":"local.txt","before":"before","after":"after"}
        ]);
        let path = app
            .b
            .store
            .workspace
            .join(format!("{}-changes.json", app.b.session));
        fs::write(path, edits.to_string()).unwrap();
        app.command("/undo turn".into()).unwrap();
        assert!(app.panel.as_ref().unwrap().1.contains("Outside workspace"));
        press(&mut app, K::Esc);
        assert_eq!(fs::read_to_string(&outside).unwrap(), "after");
        assert_eq!(fs::read_to_string(&inside).unwrap(), "after");
        app.command("/undo turn".into()).unwrap();
        press(&mut app, K::Char('t'));
        assert_eq!(fs::read_to_string(&outside).unwrap(), "before");
        assert_eq!(fs::read_to_string(&inside).unwrap(), "before");
    }
    #[test]
    fn resize_with_menu_composer_and_panel() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        for (w, h) in [
            (1, 1),
            (21, 6),
            (22, 7),
            (32, 12),
            (80, 24),
            (96, 32),
            (220, 45),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            a.panel = None;
            a.set(String::new());
            a.composer = Composer::Compact;
            terminal.draw(|f| view::render(f, &mut a)).unwrap();
            a.insert("/");
            terminal.draw(|f| view::render(f, &mut a)).unwrap();
            a.set("λ\n文💡".repeat(30));
            a.composer = Composer::Write;
            terminal.draw(|f| view::render(f, &mut a)).unwrap();
            a.command("/help".into()).unwrap();
            terminal.draw(|f| view::render(f, &mut a)).unwrap();
        }
    }
    #[tokio::test]
    async fn bash_preserves_a_live_draft_and_yields_to_approval_and_interrupt() {
        let (_dir, mut a) = fixture();
        a.task = Some(tokio::spawn(std::future::pending()));
        a.accepting = true;
        a.insert("keep this");
        press(&mut a, K::F(12));
        assert!(screen(&mut a, 38, 25).contains("No commands yet"));
        press(&mut a, K::F(12));
        assert!(a.bash.is_none() && a.input == "keep this");
        a.set("/bash".into());
        press(&mut a, K::Enter);
        assert!(a.bash.is_some() && a.pending.is_empty());
        let (reply, _rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Approve this command?".into(),
            approval: true,
            choices: None,
            reply,
        });
        assert!(a.bash.is_none() && a.question.is_some());
        press(&mut a, K::F(12));
        assert!(a.bash.is_none());
        a.answer("no".into());
        press(&mut a, K::F(12));
        a.key(KeyEvent::new(K::Char('c'), M::CONTROL)).unwrap();
        assert!(a.bash.is_none() && a.task.is_none());
    }

    #[tokio::test]
    async fn tasks_leave_chat_drafts_intact_and_yield_to_approval_prompts() {
        let (_dir, mut a) = fixture();
        a.task = Some(tokio::spawn(std::future::pending()));
        a.insert("Draft");
        press(&mut a, K::F(2));
        assert!(screen(&mut a, 36, 25).contains("No runs yet"));
        press(&mut a, K::F(2));
        assert!(a.tasks.is_none() && a.input == "Draft");
        a.command("/tasks".into()).unwrap();
        let (reply, _rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Approve?".into(),
            approval: true,
            choices: None,
            reply,
        });
        assert!(a.tasks.is_none() && a.question.is_some());
        a.interrupt();
        assert_eq!(a.input, "Draft");
    }

    #[tokio::test]
    async fn quota_is_independent_of_active_work_and_yields_to_questions() {
        let (_dir, mut a) = fixture();
        a.task = Some(tokio::spawn(std::future::pending()));
        a.b.model = "ollama:test".into();
        a.insert("Keep my draft");
        press(&mut a, K::F(10));
        assert!(screen(&mut a, 74, 24).contains("No connected accounts"));
        press(&mut a, K::F(8));
        assert!(screen(&mut a, 74, 24).contains("Settings   /   Accounts"));
        press(&mut a, K::Esc);
        press(&mut a, K::Esc);
        assert_eq!(a.input, "Keep my draft");
        a.set("/quota".into());
        press(&mut a, K::Enter);
        assert!(a.quota.is_some() && a.task.is_some());
        press(&mut a, K::Char('r'));
        press(&mut a, K::End);
        assert!(screen(&mut a, 22, 7).contains("F8 accounts"));
        let (reply, _rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Approve?".into(),
            approval: true,
            choices: None,
            reply,
        });
        assert!(a.quota.is_none() && a.question.is_some());
        a.interrupt();
    }

    #[tokio::test]
    async fn active_run_allows_browsing_and_appearance_without_replacing_the_task() {
        let (_dir, mut a) = fixture();
        a.command("/model ollama:fixture".into()).unwrap();
        a.b.settings
            .models
            .insert("other".into(), "ollama:test".into());
        a.b.store.configure(&a.b.settings).unwrap();
        let task = tokio::spawn(std::future::pending());
        let id = task.id();
        a.task = Some(task);
        a.accepting = true;
        a.context.used = 8765;
        a.insert("Keep this draft");
        press(&mut a, K::F(7));
        press(&mut a, K::Down);
        for k in [K::Char('a'), K::Char('r'), K::Char('d'), K::Char('y')] {
            press(&mut a, k);
            assert!(screen(&mut a, 64, 18).contains("switch next turn"));
        }
        assert_eq!(a.b.model, "ollama:fixture");
        press(&mut a, K::Char('e'));
        assert!(screen(&mut a, 46, 21).contains("Model details"));
        a.key(KeyEvent::new(K::Char('s'), M::CONTROL)).unwrap();
        press(&mut a, K::Esc);
        press(&mut a, K::Esc);
        press(&mut a, K::F(8));
        assert!(screen(&mut a, 34, 24).contains("Read only"));
        press(&mut a, K::Down);
        press(&mut a, K::Enter);
        for key in [K::Enter, K::Char('r'), K::Char('d'), K::Char('y')] {
            press(&mut a, key);
            assert_eq!(a.task.as_ref().unwrap().id(), id);
        }
        press(&mut a, K::Esc);
        press(&mut a, K::Down);
        press(&mut a, K::Enter);
        for _ in 0..7 {
            press(&mut a, K::Tab);
        }
        assert!(screen(&mut a, 74, 29).contains("Thinking"));
        a.editor.as_mut().unwrap().paste("#c3a9ed");
        press(&mut a, K::Enter);
        assert_eq!(a.b.store.settings().unwrap().palette["thinking"], "#c3a9ed");
        for _ in 0..3 {
            press(&mut a, K::Down);
        }
        press(&mut a, K::Enter);
        press(&mut a, K::Char(' '));
        assert!(a.b.store.settings().unwrap().disabled_tools.is_empty());
        press(&mut a, K::Esc);
        press(&mut a, K::Esc);
        assert_eq!(a.input, "Keep this draft");
        assert_eq!(a.context.used, 8765);
        press(&mut a, K::Enter);
        assert_eq!(a.pending.front().unwrap(), "Keep this draft");
        a.insert("/sett");
        press(&mut a, K::Enter);
        assert!(a.preferences.is_some());
        press(&mut a, K::Esc);
        for cmd in [
            "/model add",
            "/compact",
            "/fork copy",
            "/refresh copilot",
            "/new",
            "/effort high",
            "/mcp",
            "/undo",
        ] {
            a.toast = None;
            a.set(cmd.into());
            press(&mut a, K::Enter);
            assert!(a.toast.is_some(), "{cmd}");
            assert_eq!(a.input, cmd);
            assert_eq!(a.task.as_ref().unwrap().id(), id);
        }
        a.set("/transcript".into());
        press(&mut a, K::Enter);
        assert!(a.panel.is_some());
        press(&mut a, K::Esc);
        press(&mut a, K::F(7));
        press(&mut a, K::Down);
        a.task.as_ref().unwrap().abort();
        a.b.take_pending();
        a.event(Event::Done(Ok("done".into())));
        press(&mut a, K::Enter);
        assert_eq!(a.b.model, "other");
    }

    #[tokio::test]
    async fn up_withdraws_only_the_newest_pending_message_for_editing() {
        let (_dir, mut a) = fixture();
        a.task = Some(tokio::spawn(std::future::pending()));
        a.accepting = true;
        for prompt in ["first", "second\n界"] {
            a.insert(prompt);
            press(&mut a, K::Enter);
        }
        let queued = screen(&mut a, 52, 20);
        assert!(queued.contains("Queued (2)") && queued.contains("↑ edit"));
        press(&mut a, K::Up);
        assert_eq!(a.input, "second\n界");
        assert_eq!(a.cursor, a.input.len());
        assert_eq!(a.pending, ["first"]);
        a.insert(" edited");
        press(&mut a, K::Enter);
        let claimed = a.b.take_pending();
        assert_eq!(claimed, ["first", "second\n界 edited"]);
        // The worker won the race, but the TUI hasn't received its events.
        press(&mut a, K::Up);
        assert!(a.input.is_empty());
        assert_eq!(a.pending, claimed);
        for text in claimed {
            a.event(Event::FollowUp(text));
        }
        assert!(a.pending.is_empty());
        press(&mut a, K::Up);
        assert_eq!(a.input, "second\n界 edited");
        assert!(a.b.take_pending().is_empty());
    }

    #[tokio::test]
    async fn switching_defers_new_input_and_preserves_the_current_turn() {
        let (_dir, mut a) = fixture();
        a.command("/model ollama:alpha".into()).unwrap();
        a.b.settings
            .models
            .insert("second".into(), "ollama:beta".into());
        a.b.store.configure(&a.b.settings).unwrap();
        let active = a.b.clone();
        a.task = Some(tokio::spawn(std::future::pending()));
        a.running_model = Some(active.model.clone());
        a.accepting = true;
        let id = a.task.as_ref().unwrap().id();
        a.insert("unsent");
        press(&mut a, K::F(7));
        press(&mut a, K::Down);
        press(&mut a, K::Enter);
        assert!(a.switching() && a.input == "unsent");
        assert_eq!(a.b.target(), "ollama:beta");
        assert_eq!(active.target(), "ollama:alpha");
        assert_eq!(a.b.store.settings().unwrap().model, "second");
        assert_eq!(a.task.as_ref().unwrap().id(), id);
        assert!(screen(&mut a, 90, 25).contains("→ second"));
        press(&mut a, K::Enter);
        assert!(active.take_pending().is_empty());
        assert_eq!(a.deferred, ["unsent"]);
        press(&mut a, K::Up);
        assert_eq!(a.input, "unsent");
        assert!(a.deferred.is_empty() && a.pending.is_empty());
        press(&mut a, K::Enter);
        assert_eq!(a.deferred, ["unsent"]);
        a.set("/model ollama:alpha".into());
        press(&mut a, K::Enter);
        assert!(!a.switching());
        a.interrupt();
        assert_eq!(a.input, "unsent");
    }

    #[test]
    fn copilot_protocol_is_visible_only_for_copilot_on_add_and_edit() {
        let (_dir, mut a) = fixture();
        a.command("/model add".into()).unwrap();
        assert!(!screen(&mut a, 84, 30).contains("Copilot API"));
        press(&mut a, K::Left);
        press(&mut a, K::Left);
        assert!(screen(&mut a, 84, 30).contains("Copilot API mode"));
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("sample");
        for _ in 0..9 {
            press(&mut a, K::Tab);
        }
        press(&mut a, K::Right);
        press(&mut a, K::Enter);
        assert_eq!(a.b.options().endpoint, "chat");
        a.command("/model edit".into()).unwrap();
        assert!(screen(&mut a, 84, 30).contains("Copilot API mode"));
        for _ in 0..3 {
            press(&mut a, K::Up);
        }
        press(&mut a, K::Right);
        assert!(!screen(&mut a, 84, 30).contains("Copilot API"));
        press(&mut a, K::Enter);
        assert_eq!(a.b.options().endpoint, "");
    }

    #[test]
    fn pricing_editor_validates_rates_and_usage_marks_incomplete_totals() {
        let (_dir, mut a) = fixture();
        a.command("/model ollama:fixture".into()).unwrap();
        a.command("/model edit".into()).unwrap();
        for _ in 0..7 {
            press(&mut a, K::Tab);
        }
        a.editor.as_mut().unwrap().paste("-1");
        press(&mut a, K::Enter);
        assert!(screen(&mut a, 84, 30).contains("non-negative"));
        a.key(KeyEvent::new(K::Char('u'), M::CONTROL)).unwrap();
        for v in ["2.5", "8", "0", "3"] {
            a.editor.as_mut().unwrap().paste(v);
            press(&mut a, K::Tab);
        }
        press(&mut a, K::Enter);
        let opts = a.b.options();
        assert_eq!(opts.cost_input, Some(2.5));
        assert_eq!(opts.cost_output, Some(8.0));
        assert_eq!(opts.cost_cache_read, Some(0.));
        assert_eq!(opts.cost_cache_creation, Some(3.));
        a.event(Event::ModelUsage(ultron_core::ModelUsage {
            requests: 1,
            model: "ollama:fixture".into(),
            input: 1000,
            output: 100,
            unpriced_tokens: 100,
            estimated_usd: 0.0025,
            ..Default::default()
        }));
        a.command("/cost".into()).unwrap();
        let text = screen(&mut a, 82, 30);
        assert!(text.contains("$0.002500 partial") && text.contains("100 tokens have no price"));
        assert!(screen(&mut a, 36, 30).contains("Estimated cost"));
    }

    #[test]
    fn portrait_usage_shows_token_and_task_shares_without_clipping_the_ledger() {
        use ultron_core::{ModelUsage, UsageKind};
        let (_dir, mut a) = fixture();
        for (kind, requests, usd) in [
            (UsageKind::Chat, 70, 1.),
            (UsageKind::Compaction, 10, 2.),
            (UsageKind::Subagent, 15, 3.),
            (UsageKind::SubagentCompaction, 5, 4.),
        ] {
            a.event(Event::ModelUsage(ModelUsage {
                model: "model".into(),
                kind,
                requests,
                estimated_usd: usd,
                input: 1000,
                cache_read: 800,
                cache_written: 100,
                output: 100,
                ..Default::default()
            }));
        }
        a.command("/cost".into()).unwrap();
        for aspect in [1.5, 2., 2.7] {
            a.cell_aspect = aspect;
            let wide = screen(&mut a, 128, 84);
            assert!(wide.contains("Cost by task") && wide.contains("40.0%") && wide.contains('▀'));
            assert!(
                wide.contains("80.0%") && wide.contains("72.7%") && wide.contains("70 requests")
            );
            assert!(wide.contains("Subagent summary") && wide.contains("By model and task"));
        }
        press(&mut a, K::Tab);
        assert!(screen(&mut a, 128, 84).contains("Tokens by task"));
        press(&mut a, K::Tab);
        assert!(screen(&mut a, 128, 84).contains("70.0%"));
        assert!(!screen(&mut a, 128, 25).contains('▀'));
        assert!(screen(&mut a, 42, 84).contains("Cache reads"));
    }

    #[test]
    fn full_screen_usage_ranks_live_rows_and_preserves_the_draft() {
        let (_dir, mut a) = fixture();
        a.insert("draft");
        a.command("/usage".into()).unwrap();
        let empty = screen(&mut a, 90, 32);
        assert!(empty.contains("No requests tracked"));
        assert!(empty.starts_with("\n  Usage"));
        assert!(empty.ends_with('\n') && empty.lines().last().unwrap().contains("Esc"));
        for (model, requests, input, estimated_usd) in [
            ("pricey", 2, 1000, 1.25),
            ("busy", 1, 8000, 0.5),
            ("frequent", 5, 3000, 0.1),
        ] {
            a.event(Event::ModelUsage(ultron_core::ModelUsage {
                model: model.into(),
                requests,
                input,
                estimated_usd,
                cache_read: input / 2,
                ..Default::default()
            }));
        }
        let wide = screen(&mut a, 112, 35);
        assert!(wide.contains("$1.8500") && wide.contains("50.0%") && wide.contains("Token mix"));
        assert!(wide.find("pricey").unwrap() < wide.find("busy").unwrap());
        press(&mut a, K::Tab);
        let tokens = screen(&mut a, 112, 35);
        assert!(tokens.find("busy").unwrap() < tokens.find("pricey").unwrap());
        press(&mut a, K::Right);
        let requests = screen(&mut a, 112, 35);
        assert!(requests.find("frequent").unwrap() < requests.find("busy").unwrap());
        for (w, h) in [(22, 7), (36, 18), (60, 16), (80, 24), (144, 55)] {
            press(&mut a, K::Home);
            let top = screen(&mut a, w, h);
            assert!(top.contains("Estimated cost") && top.lines().last().unwrap().contains("Esc"));
            press(&mut a, K::End);
            assert!(screen(&mut a, w, h).contains("busy"));
        }
        press(&mut a, K::Esc);
        assert!(a.panel.is_none());
        assert_eq!(a.input, "draft");
    }

    #[test]
    fn compaction_selector_preserves_the_chat_model_and_can_be_reset() {
        let (_dir, mut a) = fixture();
        a.command("/model ollama:main".into()).unwrap();
        a.b.settings
            .models
            .insert("small".into(), "ollama:summary".into());
        a.b.store.configure(&a.b.settings).unwrap();
        a.editor = Some(Editor::form(&a.b, config::Section::Agent, None));
        press(&mut a, K::Up);
        assert!(screen(&mut a, 85, 24).contains("0 disables"));
        a.key(KeyEvent::new(K::Char('u'), M::CONTROL)).unwrap();
        press(&mut a, K::Char('0'));
        press(&mut a, K::Up);
        assert!(screen(&mut a, 85, 24).contains("Follow chat model"));
        press(&mut a, K::Left);
        press(&mut a, K::Enter);
        assert_eq!(a.b.store.settings().unwrap().compaction_model, "small");
        assert_eq!(
            a.b.store
                .settings()
                .unwrap()
                .foreground_promote_after_seconds,
            0
        );
        assert_eq!(a.b.model, "ollama:main");
        a.command("/compact-model default".into()).unwrap();
        assert!(a.b.store.settings().unwrap().compaction_model.is_empty());
        assert!(a.command("/compact-model typo".into()).is_err());
    }

    #[test]
    fn picker_changes_model_and_persists() {
        let (_dir, mut a) = fixture();
        let catalog = a.b.store.home.join("chatgpt-models.json");
        std::fs::write(catalog, r#"["chatgpt:first","chatgpt:second"]"#).unwrap();
        a.command("/model chatgpt:first".into()).unwrap();
        a.command("/model".into()).unwrap();
        press(&mut a, K::Down);
        press(&mut a, K::Enter);
        assert_eq!(a.b.store.settings().unwrap().model, "chatgpt:second");
        assert_eq!(a.b.models(), ["chatgpt:first", "chatgpt:second"]);
    }

    #[test]
    fn setup_preserves_an_unsent_draft_and_never_auto_submits() {
        let (_dir, mut a) = fixture();
        assert!(a.b.models().is_empty());
        assert!(screen(&mut a, 80, 30).contains("No model selected"));
        a.insert("Investigate **parser**");
        a.png = Some(vec![1, 2]);
        press(&mut a, K::Left);
        let cursor = a.cursor;
        press(&mut a, K::F(5));
        press(&mut a, K::Tab);
        a.key(KeyEvent::new(K::Enter, M::CONTROL)).unwrap();
        for (w, h) in [(22, 7), (34, 48), (95, 25)] {
            let setup = screen(&mut a, w, h);
            for label in [
                "No models configured",
                "ChatGPT",
                "GitHub Copilot",
                "Antigravity",
                "Add a model",
                "Esc",
            ] {
                assert!(setup.contains(label), "{setup}");
            }
        }
        press(&mut a, K::Esc);
        assert!(a.composer.preview());
        assert_eq!(a.cursor, cursor);
        press(&mut a, K::F(7));
        press(&mut a, K::End);
        press(&mut a, K::Enter);
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("fixture");
        press(&mut a, K::Enter);
        assert!(a.editor.is_none());
        assert!(a.composer.preview());
        assert_eq!(a.input, "Investigate **parser**");
        assert_eq!(a.png, Some(vec![1, 2]));
        assert!(a.task.is_none() && a.log.is_empty() && a.history.is_empty());
        assert_eq!(a.b.models(), ["openai:fixture"]);
        assert_eq!(a.b.store.settings().unwrap().model, "openai:fixture");
    }

    #[test]
    fn setup_offers_login_and_first_success_prompts_for_a_model() {
        let (_dir, mut a) = fixture();
        press(&mut a, K::Enter);
        let editor = a.editor.as_mut().unwrap();
        for provider in crate::config::PROVIDERS {
            let action = editor.key(&mut a.b, KeyEvent::new(K::Enter, M::NONE), false);
            assert!(matches!(action, Action::Launch(cmd) if cmd == provider.2));
            editor.key(&mut a.b, KeyEvent::new(K::Down, M::NONE), false);
        }
        a.editor = None;
        a.account_task = true;
        a.insert("Unsent text");
        std::fs::write(
            a.b.store.home.join("copilot-models.json"),
            r#"["copilot:fixture"]"#,
        )
        .unwrap();
        a.event(Event::Done(Ok("Connected copilot".into())));
        assert!(!a.b.has_model());
        assert!(screen(&mut a, 80, 30).contains("copilot:fixture"));
        press(&mut a, K::Enter);
        assert_eq!(a.b.target(), "copilot:fixture");
        assert_eq!(a.input, "Unsent text");
        assert!(a.task.is_none());
        a.account_task = true;
        a.event(Event::Done(Ok("Refreshed copilot".into())));
        assert!(a.editor.is_none());
    }

    #[test]
    fn deleting_the_last_alias_returns_to_setup_without_a_phantom_target() {
        let (_dir, mut a) = fixture();
        a.command("/model add".into()).unwrap();
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("fixture");
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("work");
        press(&mut a, K::Enter);
        assert_eq!(a.b.models(), ["work"]);
        press(&mut a, K::F(7));
        a.editor.as_mut().unwrap().paste("xyz");
        assert!(screen(&mut a, 80, 24).contains("No matches"));
        press(&mut a, K::Enter);
        assert!(a.editor.is_some());
        press(&mut a, K::Esc);
        press(&mut a, K::Char('d'));
        press(&mut a, K::Char('y'));
        assert!(!a.b.has_model());
        assert!(a.b.models().is_empty());
        assert!(a.b.store.settings().unwrap().model.is_empty());
        a.command("/effort high".into()).unwrap();
        assert!(screen(&mut a, 80, 24).contains("No models configured"));
        assert!(a.b.settings.effort.is_empty());
    }

    #[test]
    fn approval_keeps_existing_draft_and_defaults_to_no() {
        let (_dir, mut a) = fixture();
        a.insert("yes");
        let (reply, mut answer) = oneshot::channel();
        a.event(Event::Question {
            prompt: "run?".into(),
            approval: true,
            choices: None,
            reply,
        });
        a.key(KeyEvent::new(K::Enter, M::NONE)).unwrap();
        assert_eq!(answer.try_recv().unwrap(), "");
        assert_eq!(a.input, "yes");
    }
    #[test]
    fn preview_and_sent_messages_render_markdown_without_changing_source() {
        let (_dir, mut a) = fixture();
        let body =
            "# Review\n\n**Important** *details* with `code` 界\n\n~~~rust\nlet x = 42;\n~~~";
        a.insert(body);
        press(&mut a, K::Left);
        let cursor = a.cursor;
        press(&mut a, K::F(5));
        assert!(screen(&mut a, 64, 26).contains("**Important**"));
        press(&mut a, K::Tab);
        let preview = screen(&mut a, 64, 26);
        assert!(
            preview.contains("Important details with code") && preview.contains("let x = 42;"),
            "{preview}"
        );
        assert!(!preview.contains("**") && !preview.contains("~~~"));
        press(&mut a, K::Enter);
        press(&mut a, K::Char('x'));
        press(&mut a, K::Esc);
        assert_eq!(a.composer, Composer::Write);
        assert_eq!((&a.input[..], a.cursor), (body, cursor));
        press(&mut a, K::F(5));
        a.set(String::new());
        a.event(Event::FollowUp(body.into()));
        for cmd in ["", "/transcript"] {
            if !cmd.is_empty() {
                a.command(cmd.into()).unwrap();
            }
            let text = screen(&mut a, 80, 28);
            assert!(
                text.contains("You")
                    && text.contains("Important details with code")
                    && !text.contains("**"),
                "{text}"
            );
        }
        assert_eq!(a.log[0].1, body);
    }

    #[test]
    fn preview_has_independent_scrolling_and_resumes_after_a_question() {
        let (_dir, mut a) = fixture();
        a.insert(&format!(
            "Start\n\n{}\nEnd of draft",
            "More text\n\n".repeat(40)
        ));
        a.scroll = 2;
        press(&mut a, K::F(5));
        press(&mut a, K::Tab);
        assert!(screen(&mut a, 40, 15).contains("Start"));
        press(&mut a, K::PageDown);
        assert!(!screen(&mut a, 40, 15).contains("Start"));
        press(&mut a, K::End);
        assert!(screen(&mut a, 40, 15).contains("End of draft"));
        assert_eq!(a.scroll, 2);
        let (reply, mut answer) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Pick a name".into(),
            approval: false,
            choices: None,
            reply,
        });
        assert!(!screen(&mut a, 48, 18).contains("Preview"));
        a.insert("Demo");
        press(&mut a, K::Enter);
        assert_eq!(answer.try_recv().unwrap(), "Demo");
        assert!(a.composer.preview() && screen(&mut a, 40, 15).contains("End of draft"));
        press(&mut a, K::Home);
        assert!(screen(&mut a, 22, 7).contains("Start"));
        a.mouse(event::MouseEvent {
            kind: event::MouseEventKind::Down(event::MouseButton::Left),
            row: 2,
            column: 4,
            modifiers: M::NONE,
        });
        assert_eq!(a.composer, Composer::Write);
        a.set(String::new());
        a.insert("/mo");
        press(&mut a, K::Tab);
        assert_eq!(a.input, "/model ");
        press(&mut a, K::BackTab);
        assert!(a.composer.preview());
    }

    #[test]
    fn send_from_preview_preserves_markdown_in_history_and_followups() {
        let (_dir, mut a) = fixture();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        a.task = Some(runtime.spawn(std::future::pending()));
        a.accepting = true;
        a.insert("**Keep** the `header`");
        press(&mut a, K::F(5));
        press(&mut a, K::Tab);
        a.key(KeyEvent::new(K::Enter, M::CONTROL)).unwrap();
        assert_eq!(a.composer, Composer::Compact);
        assert_eq!(a.history, ["**Keep** the `header`"]);
        assert_eq!(a.pending[0], a.history[0]);
        assert!(a.input.is_empty());
    }

    #[test]
    fn composer_send_keys_work_in_both_tabs_without_changing_enter() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for preview in [false, true] {
            for key in [
                KeyEvent::new(K::Enter, M::CONTROL),
                KeyEvent::new(K::Enter, M::SUPER),
                KeyEvent::new(K::Char('j'), M::CONTROL),
                KeyEvent::new(K::Char('\n'), M::CONTROL),
            ] {
                let (_dir, mut a) = fixture();
                a.task = Some(runtime.spawn(std::future::pending()));
                a.accepting = true;
                press(&mut a, K::F(5));
                a.insert("First");
                press(&mut a, K::Enter);
                a.insert("Second");
                if preview {
                    press(&mut a, K::Tab);
                    press(&mut a, K::Enter);
                }
                assert_eq!(a.input, "First\nSecond");
                assert!(a.pending.is_empty());
                a.key(key).unwrap();
                assert_eq!(a.pending[0], "First\nSecond");
                assert_eq!(a.composer, Composer::Compact);
                assert!(a.input.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn interrupt_rejects_late_events_and_restores_editable_input() {
        let (_dir, mut a) = fixture();
        a.task = Some(tokio::spawn(std::future::pending()));
        a.insert("keep this draft");
        a.composer = Composer::Preview { offset: 0, page: 1 };
        a.loop_goal = Some("retry".into());
        a.pending.push_back("queued".into());
        a.b.queue_followup("queued".into());
        let old = a.tx.clone();
        old.send(Event::Done(Ok("late".into()))).unwrap();
        let (reply, mut answer) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Approve?".into(),
            approval: true,
            choices: None,
            reply,
        });
        a.insert("unfinished answer");
        a.key(KeyEvent::new(K::Char('c'), M::CONTROL)).unwrap();
        assert!(a.task.is_none() && a.question.is_none() && a.loop_goal.is_none());
        assert!(a.pending.is_empty() && a.b.take_pending().is_empty());
        assert!(matches!(
            answer.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert_eq!(a.composer, Composer::Write);
        assert_eq!(a.input, "keep this draft");
        assert!(old.send(Event::Text("cancelled".into())).is_err());
        assert!(a.rx.try_recv().is_err());
        press(&mut a, K::Char('!'));
        assert_eq!(a.input, "keep this draft!");
        assert_eq!(a.log.last().unwrap().1, "Interrupted");
    }

    #[test]
    fn quit_shortcuts_take_priority_over_choices_and_interrupt_stays_in_app() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for shortcut in ['q', 'd'] {
            let (_dir, mut a) = fixture();
            a.task = Some(runtime.spawn(std::future::pending()));
            a.key(KeyEvent::new(K::Char('c'), M::CONTROL)).unwrap();
            assert!(!a.quit && a.task.is_none());
            let (reply, mut rx) = oneshot::channel();
            a.event(Event::Question {
                prompt: "Allow the command?".into(),
                approval: true,
                choices: Some(ultron_core::Choices {
                    options: vec!["No".into(), "Yes".into()],
                    multi_select: false,
                    allow_other: false,
                    allow_cancel: true,
                }),
                reply,
            });
            a.key(KeyEvent::new(K::Char(shortcut), M::CONTROL)).unwrap();
            assert!(a.quit);
            assert!(matches!(
                rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
    }

    #[test]
    fn unicode_composer_moves_by_character() {
        let (_dir, mut a) = fixture();
        a.composer = Composer::Write;
        a.insert("λ💡\n文");
        a.key(KeyEvent::new(K::Up, M::NONE)).unwrap();
        a.key(KeyEvent::new(K::Backspace, M::NONE)).unwrap();
        assert_eq!(a.input, "💡\n文");
    }
    fn press(a: &mut App, key: K) {
        a.key(KeyEvent::new(key, M::NONE)).unwrap()
    }
    #[test]
    fn persistent_slash_history_restores_draft_and_named_session() {
        let (_dir, mut a) = fixture();
        let id = a.b.session.clone();
        a.insert("/rename Parser cleanup");
        press(&mut a, K::Enter);
        assert_eq!(a.title, "Parser cleanup");
        a.insert("/new");
        press(&mut a, K::Enter);
        let mut a = build_app(Backend::open(a.b.store.clone()).unwrap(), true).unwrap();
        a.insert("work in progress");
        press(&mut a, K::Up);
        assert_eq!(a.input, "/new");
        press(&mut a, K::Up);
        assert_eq!(a.input, "/rename Parser cleanup");
        press(&mut a, K::Down);
        press(&mut a, K::Down);
        assert_eq!(a.input, "work in progress");
        a.set("parser".into());
        a.key(KeyEvent::new(K::Char('r'), M::CONTROL)).unwrap();
        assert_eq!(a.input, "/rename Parser cleanup");
        a.set("/history".into());
        press(&mut a, K::Enter);
        press(&mut a, K::Enter);
        assert_eq!(a.b.session, id);
        assert_eq!(a.title, "Parser cleanup");
    }
    #[test]
    fn model_and_logo_edits_persist() {
        let (_dir, mut a) = fixture();
        press(&mut a, K::F(7));
        press(&mut a, K::Char('a'));
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("gpt-5.2");
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("work");
        press(&mut a, K::Enter);
        assert_eq!(a.b.target(), "openai:gpt-5.2");
        a.command("/model edit".into()).unwrap();
        press(&mut a, K::Right);
        press(&mut a, K::Enter);
        let saved = a.b.store.settings().unwrap();
        assert_eq!(saved.model, "work");
        assert!(saved.effort.contains_key("work"));
        a.command("/theme".into()).unwrap();
        for color in ["#33ddff", "#aaccee"] {
            a.key(KeyEvent::new(K::Char('u'), M::CONTROL)).unwrap();
            a.editor.as_mut().unwrap().paste(color);
            press(&mut a, K::Tab);
        }
        press(&mut a, K::Enter);
        let saved = a.b.store.settings().unwrap();
        assert_eq!(saved.theme, "#33ddff");
        assert_eq!(saved.logo_color, "#aaccee");
        assert!(!a.motion);
    }
    fn screen(a: &mut App, width: u16, height: u16) -> String {
        use ratatui::{Terminal, backend::TestBackend};
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| view::render(f, a)).unwrap();
        let b = term.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn feedback_changes_only_the_rails_and_meter_and_respects_reduced_motion() {
        use ratatui::{Terminal, backend::TestBackend};
        for motion in [false, true] {
            let (_dir, mut a) = fixture();
            a.motion = motion;
            let mut term = Terminal::new(TestBackend::new(62, 26)).unwrap();
            let mut render = |a: &mut App, now| {
                term.draw(|f| view::render_at(f, a, now)).unwrap();
                term.backend().buffer().clone()
            };
            let mut check = |a: &mut App, expected| {
                let now = Instant::now();
                assert_eq!(a.feedback.active(now), motion);
                let start = render(a, now);
                let mid = render(a, now + Duration::from_millis(90));
                let end = render(a, now + Duration::from_millis(250));
                let mut changed = false;
                for ((before, during), after) in
                    start.content.iter().zip(&mid.content).zip(&end.content)
                {
                    if before != after || during != after {
                        changed = true;
                        assert_eq!(before.symbol(), expected);
                        assert_eq!(during.symbol(), expected);
                        assert_eq!(after.symbol(), expected);
                        assert_eq!(before.bg, after.bg);
                    }
                }
                assert_eq!(changed, motion);
            };
            a.event(Event::Notification(
                ultron_core::Level::Info,
                "**Ready**".into(),
            ));
            check(&mut a, "▎");
            a.feedback = Default::default();
            a.event(Event::Result(
                "todo_write".into(),
                json!([
                    {"status":"completed","content":"One"},
                    {"status":"pending","content":"Two"}
                ])
                .to_string(),
            ));
            check(&mut a, "━");
            a.feedback = Default::default();
            for approval in [false, true] {
                let (reply, _rx) = oneshot::channel();
                a.event(Event::Question {
                    prompt: "Proceed?".into(),
                    approval,
                    choices: None,
                    reply,
                });
                check(&mut a, "▎");
                a.answer("no".into());
                assert!(!a.feedback.active(Instant::now()));
            }
        }
    }

    #[test]
    fn todo_events_update_only_the_session_dock_and_yield_to_interactions() {
        let (_dir, mut a) = fixture();
        let mut session = a.b.store.load_or_new(&a.b.session).unwrap();
        session.transcript = vec![("You".into(), "Plan".into())];
        a.b.store.save(&session).unwrap();
        a.log = session.transcript;
        let tasks = json!([
            {"status":"completed", "content":"Investigate"},
            {"status":"pending", "content":"Audit"},
            {"status":"in_progress", "active_form":"Testing the parser", "content":"Run tests"},
            {"status":"pending", "content":"Document"}
        ])
        .to_string();
        std::fs::write(
            a.b.store
                .workspace
                .join(format!("{}-todos.json", a.b.session)),
            &tasks,
        )
        .unwrap();
        for tool in ["todo_write", "todo_update", "todo_read"] {
            a.event(Event::Tool(tool.into(), "args".into()));
            a.event(Event::Result(tool.into(), tasks.clone()));
        }
        assert_eq!(a.log.len(), 1);
        let wide = screen(&mut a, 72, 26);
        assert!(
            wide.contains("    You\n    Plan")
                && wide.contains("TODOs  1/4")
                && wide.contains("Testing the parser"),
            "{wide}"
        );
        assert!(!wide.contains("Investigate") && !wide.contains("todo_"));
        a.pending.push_back("follow-up".into());
        let short = screen(&mut a, 36, 15);
        assert!(
            short.contains("Testing")
                && short.contains("Queued (1)")
                && !short.contains("Document"),
            "{short}"
        );
        a.pending.clear();
        a.insert("/tod");
        let menu = screen(&mut a, 52, 23);
        assert!(menu.contains("/todos") && !menu.contains("Testing the parser"));
        press(&mut a, K::Enter);
        assert!(screen(&mut a, 54, 20).contains("Investigate"));
        press(&mut a, K::Esc);
        let (reply, _rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Which suite?".into(),
            approval: false,
            choices: None,
            reply,
        });
        let asking = screen(&mut a, 52, 23);
        assert!(asking.contains("Which suite?") && !asking.contains("TODOs"));
        a.insert("Both");
        press(&mut a, K::Enter);
        assert!(screen(&mut a, 52, 23).contains("Testing the parser"));
        a.command("/new".into()).unwrap();
        assert!(a.todos.is_empty());
        a.command("/resume Plan".into()).unwrap();
        assert_eq!(a.todos.len(), 4);
        a.todos.clear();
        a.event(Event::Result("todo_read".into(), "[ … truncated".into()));
        assert_eq!(a.todos.len(), 4);
        a.event(Event::Result(
            "todo_update".into(),
            r#"[{"status":"completed","content":"Done"}]"#.into(),
        ));
        assert!(screen(&mut a, 52, 23).contains("1/1  Complete"));
        a.event(Event::Result("todo_write".into(), "[]".into()));
        assert!(!screen(&mut a, 52, 23).contains("TODOs"));
    }

    #[test]
    fn activity_is_full_screen_and_reverses_groups_without_reversing_output() {
        let (_dir, mut a) = fixture();
        a.event(Event::FollowUp("**Original request**".into()));
        a.event(Event::Tool("execute_shell".into(), "echo hello".into()));
        a.event(Event::Result(
            "execute_shell".into(),
            "exit 0\nfirst row\n\x1b[32msecond row\x1b[0m".into(),
        ));
        a.event(Event::Notification(
            ultron_core::Level::Info,
            "**Verified**".into(),
        ));
        a.event(Event::Text("# Most recent".into()));
        press(&mut a, K::F(3));
        let text = screen(&mut a, 148, 50);
        let mut rest = text.as_str();
        for expected in [
            "Newest first",
            "Most recent",
            "Verified",
            "execute_shell",
            "echo hello",
            "exit 0",
            "first row",
            "second row",
            "Original request",
            "Esc Back",
        ] {
            rest = rest
                .split_once(expected)
                .unwrap_or_else(|| panic!("{expected} missing or out of sequence in {text}"))
                .1;
        }
        assert!(text.lines().nth(1).unwrap().starts_with("  Activity"));
        assert!(!text.contains("**") && !text.contains("[32m") && !text.contains("↳"));
        press(&mut a, K::Tab);
        let text = screen(&mut a, 64, 32);
        assert!(
            text.contains("Oldest first")
                && text.find("Original request") < text.find("Most recent")
        );
        press(&mut a, K::F(3));
        press(&mut a, K::F(3));
        assert!(screen(&mut a, 22, 7).contains("Most recent"));
        press(&mut a, K::End);
        assert!(screen(&mut a, 32, 9).contains("Original request"));
        press(&mut a, K::Home);
        assert!(screen(&mut a, 40, 16).contains("Most recent"));
        a.event(Event::Tool("read_file".into(), "sample".into()));
        assert!(screen(&mut a, 40, 16).contains("sample"));
        a.event(Event::Result("read_file".into(), "Read 2 lines".into()));
        let text = screen(&mut a, 40, 16);
        assert_eq!(text.matches("read_file").count(), 1);
        assert!(text.contains("Read 2 lines"));
    }

    #[test]
    fn shell_preview_is_physically_bounded_and_activity_keeps_the_report() {
        let (_dir, mut a) = fixture();
        let command = format!("printf 'λ'\n{}", "界".repeat(90));
        let report = format!("exit 1\n{}\nsecond\nthird\nlast", "x".repeat(200));
        a.event(Event::Tool("execute_shell".into(), command.clone()));
        a.event(Event::Result("execute_shell".into(), report.clone()));
        for w in [22, 40, 80] {
            let text = screen(&mut a, w, 22);
            let rows: Vec<_> = text.lines().collect();
            assert!(
                rows[3].contains("…") && rows[4].contains("exit 1"),
                "{text}"
            );
            assert!(
                rows[5].contains("…") && rows[6].contains("second") && rows[6].contains("F3"),
                "{text}"
            );
            assert!(!text.contains("third") && !text.contains("last"));
        }
        press(&mut a, K::F(3));
        let body = screen(&mut a, 94, 28);
        assert!(
            body.contains("printf 'λ'") && body.contains("exit 1") && body.contains("last"),
            "{body}"
        );
        assert_eq!(body.matches('界').count(), 90);
        assert!(body.matches('x').count() >= 200);
    }

    #[test]
    fn drag_copy_joins_soft_wraps_and_preserves_newlines_and_indentation() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        let text = "1234567890123456789012 next **word**\nAnother line with 界 and e\u{301}.\n\n~~~text\n  long_identifier_with_more_than_twenty_columns\n    indented\n~~~";
        let expected = "1234567890123456789012 next word\nAnother line with 界 and e\u{301}.\n\n  long_identifier_with_more_than_twenty_columns\n    indented";
        for role in ["Ultron", "You", "Notification · Info"] {
            a.log = vec![(role.into(), text.into())];
            for w in [24, 48, 80] {
                let mut term = Terminal::new(TestBackend::new(w, 34)).unwrap();
                term.draw(|f| {
                    view::render(f, &mut a);
                    let buf = f.buffer_mut();
                    let line = |needle: &str| {
                        (0..34)
                            .find(|&y| {
                                (0..w)
                                    .map(|x| buf[(x, y)].symbol())
                                    .collect::<String>()
                                    .contains(needle)
                            })
                            .unwrap()
                    };
                    let from = (line("12345"), 0);
                    let to = (line("indented"), w - 1);
                    assert_eq!(
                        view::selection(f, from, to, false, &a.copy),
                        expected,
                        "{w} columns, {role}"
                    );
                    assert_eq!(view::selection(f, to, from, true, &a.copy), expected);
                })
                .unwrap();
            }
        }
        a.log.clear();
        let draft = "a long message with spaces and 界 and a newline\n    more text";
        a.insert(draft);
        a.composer = Composer::Write;
        let mut term = Terminal::new(TestBackend::new(32, 24)).unwrap();
        term.draw(|f| {
            view::render(f, &mut a);
            assert_eq!(view::selection(f, (4, 0), (6, 31), false, &a.copy), draft);
        })
        .unwrap();
    }

    #[test]
    fn copy_excludes_diff_and_approval_gutters_after_wrapping() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        let code = "printf '%s' 'a line that will wrap several times on a small terminal' # end";
        let mut term = Terminal::new(TestBackend::new(36, 32)).unwrap();
        let mut verify = |a: &mut App| {
            let text = screen(a, 36, 32);
            let row = |s: &str| text.lines().position(|l| l.contains(s)).unwrap() as u16;
            term.draw(|f| {
                view::render(f, a);
                assert_eq!(
                    view::selection(f, (row("printf"), 0), (row("end"), 35), false, &a.copy),
                    code
                );
            })
            .unwrap();
        };
        a.panel("Changes", String::new());
        a.review_update = Some(ultron_core::FileUpdate {
            tool: "write_file".into(),
            path: "check.sh".into(),
            action: "Created".into(),
            added: 1,
            removed: 0,
            lines: vec![ultron_core::DiffLine {
                number: 1,
                sign: '+',
                text: code.into(),
                new_hunk: false,
            }],
            omitted: 0,
            preview: false,
        });
        verify(&mut a);
        press(&mut a, K::Esc);
        let (reply, _rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: code.into(),
            approval: true,
            choices: None,
            reply,
        });
        verify(&mut a);
    }

    #[test]
    fn dialogs_center_the_header_content_and_actions_as_one_group() {
        let (_dir, mut a) = fixture();
        a.insert("unsent draft");
        for cmd in ["/settings", "/model", "/theme", "/agents reviewer"] {
            a.command(cmd.into()).unwrap();
            for (w, h) in [(44, 63), (144, 52)] {
                let text = screen(&mut a, w, h);
                let mut rows = text
                    .split('\n')
                    .enumerate()
                    .filter(|(_, row)| !row.is_empty());
                let (top, heading) = rows.next().unwrap();
                let (bottom, actions) = rows.last().unwrap();
                assert!(
                    top > 0 && top.abs_diff(h as usize - 1 - bottom) <= 1,
                    "{cmd} {text}"
                );
                assert!(
                    heading.starts_with("  ") && actions.contains("Esc"),
                    "{cmd} {text}"
                );
                if w > 120 {
                    assert!(heading.starts_with("            "), "{cmd} {text}");
                }
                assert!(!text.contains("unsent draft"));
            }
            press(&mut a, K::Esc);
            assert_eq!(a.input, "unsent draft");
        }
    }

    #[test]
    fn centered_form_cursor_tracks_unicode_and_selected_row_across_resizes() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        a.command("/model add".into()).unwrap();
        press(&mut a, K::Tab);
        a.editor.as_mut().unwrap().paste("界λ");
        for (w, h) in [(140, 60), (44, 52), (22, 7), (81, 24)] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| view::render(f, &mut a)).unwrap();
            let pos = term.get_cursor_position().unwrap();
            let buffer = term.backend().buffer();
            assert_eq!(buffer[(pos.x - 1, pos.y)].symbol(), "λ");
            assert_eq!(buffer[(pos.x - 3, pos.y)].symbol(), "界");
            let band: Vec<_> = (0..w)
                .filter(|&x| buffer[(x, pos.y)].bg == view::SURFACE)
                .collect();
            assert!(band[0].abs_diff(w - 1 - band.last().unwrap()) <= 1);
            assert_eq!(buffer[(band[0], pos.y)].symbol(), "▎");
        }
    }

    #[test]
    fn compact_dialogs_keep_selected_items_and_scrolling_accessible() {
        let (_dir, mut a) = fixture();
        press(&mut a, K::F(8));
        press(&mut a, K::End);
        for (w, h) in [(22, 7), (40, 12), (62, 64)] {
            let text = screen(&mut a, w, h);
            assert!(text.contains("▎ Logging") && text.contains("Esc"), "{text}");
        }
        press(&mut a, K::Esc);
        a.panel(
            "Preview",
            (0..80)
                .map(|n| format!("line {n}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        for _ in 0..12 {
            press(&mut a, K::PageDown);
        }
        assert!(screen(&mut a, 26, 10).contains("line 79"));
        assert!(screen(&mut a, 100, 60).contains("line 79"));
        press(&mut a, K::PageUp);
        assert!(!screen(&mut a, 100, 60).contains("line 79"));
    }

    #[test]
    fn inline_question_preserves_chat_and_expanded_draft_across_queued_prompts() {
        let (_dir, mut a) = fixture();
        a.log.push(("Ultron".into(), "Here is the plan.".into()));
        a.insert("unfinished λ");
        press(&mut a, K::Left);
        let position = a.cursor;
        a.composer = Composer::Write;
        let (first, mut answer) = oneshot::channel();
        let (second, mut next) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Which option?".into(),
            approval: false,
            choices: Some(ultron_core::Choices {
                options: vec!["One".into(), "Two".into()],
                multi_select: false,
                allow_other: true,
                allow_cancel: true,
            }),
            reply: first,
        });
        a.event(Event::Question {
            prompt: "What name?".into(),
            approval: false,
            choices: None,
            reply: second,
        });
        let view = screen(&mut a, 80, 24);
        assert!(
            view.contains("Here is the plan.") && view.contains("› One"),
            "{view}"
        );
        assert!(view.lines().skip(12).any(|l| l.contains("Which option?")));
        assert!(!view.contains("unfinished"));
        a.insert("Three");
        assert!(screen(&mut a, 44, 16).contains("Three"));
        press(&mut a, K::Enter);
        assert_eq!(answer.try_recv().unwrap(), "Three");
        assert_eq!(a.input, "");
        assert!(screen(&mut a, 44, 16).contains("What name?"));
        a.insert("Lumen");
        press(&mut a, K::Enter);
        assert_eq!(next.try_recv().unwrap(), "Lumen");
        assert!(a.question.is_none() && a.composer.expanded());
        assert_eq!(a.input, "unfinished λ");
        assert_eq!(a.cursor, position);
        assert!(a.history.is_empty());
    }

    #[test]
    fn compact_approval_shows_a_safe_default_and_pages_long_commands() {
        let (_dir, mut a) = fixture();
        a.log.push(("You".into(), "Run tests".into()));
        let (reply, mut rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: format!("Run command?\n{}last line", "echo test\n".repeat(14)),
            approval: true,
            choices: Some(ultron_core::Choices {
                options: vec![
                    "No".into(),
                    "Yes".into(),
                    "Allow shell for this session".into(),
                ],
                multi_select: false,
                allow_other: false,
                allow_cancel: true,
            }),
            reply,
        });
        let view = screen(&mut a, 42, 16);
        assert!(
            view.contains("Run tests") && view.contains("› No") && view.contains("Run command?"),
            "{view}"
        );
        assert!(!view.contains('❯'));
        for _ in 0..15 {
            press(&mut a, K::PageDown);
            screen(&mut a, 42, 16);
        }
        assert!(screen(&mut a, 42, 16).contains("last line"));
        for (w, h) in [(22, 7), (27, 10), (32, 12), (60, 20), (98, 36)] {
            assert!(screen(&mut a, w, h).contains("› No"));
        }
        press(&mut a, K::Enter);
        assert_eq!(rx.try_recv().unwrap(), "No");
    }

    #[test]
    fn reveal_is_visual_only_and_skips_on_end_or_reduced_motion() {
        let (_dir, mut a) = fixture();
        let message = "**Markdown** and Unicode 日本語 in a long reply. ".repeat(8);
        a.event(Event::Text(message.clone()));
        assert!(a.typing.is_none());
        assert!(screen(&mut a, 80, 24).contains("Markdown"));
        a.motion = true;
        a.streaming = false;
        a.event(Event::Text(message.clone()));
        a.event(Event::Done(Ok(message.clone())));
        assert!(a.typing.is_some());
        assert_eq!(a.log.last().unwrap().1, message);
        a.insert("draft");
        press(&mut a, K::End);
        assert!(a.typing.is_none());
        assert_eq!(a.input, "draft");
        assert!(!screen(&mut a, 80, 24).contains("**Markdown"));
        a.event(Event::Thinking("Excerpt".into()));
        assert!(a.typing.is_none());
        a.event(Event::Text("New text".into()));
        press(&mut a, K::PageUp);
        assert!(a.typing.is_none());
    }

    #[test]
    fn question_checklist_is_separate_from_command_history() {
        let (_dir, mut a) = fixture();
        let (reply, mut rx) = oneshot::channel();
        a.event(Event::Question {
            prompt: "Which?".into(),
            approval: false,
            choices: Some(ultron_core::Choices {
                options: vec!["a".into(), "b".into()],
                multi_select: true,
                allow_other: false,
                allow_cancel: false,
            }),
            reply,
        });
        for k in [K::Esc, K::Char(' '), K::Down, K::Char(' '), K::Enter] {
            press(&mut a, k);
        }
        assert_eq!(rx.try_recv().unwrap(), "a, b");
        assert!(a.history.is_empty());
    }
    #[test]
    fn thinking_preview_keeps_the_opening_and_activity_keeps_the_full_stream() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        a.event(Event::Thinking(
            "**First** step\nSecond\nThird\nFourth\nFifth\n".into(),
        ));
        a.event(Event::Thinking("**Final** note".into()));
        a.event(Event::Text("The ".into()));
        a.event(Event::Text("answer".into()));
        assert_eq!(a.log.len(), 2);
        assert_eq!(a.log[0].0, "Thinking");
        assert_eq!(a.log[1], ("Ultron".into(), "The answer".into()));
        for width in [36, 84] {
            let mut term = Terminal::new(TestBackend::new(width, 24)).unwrap();
            term.draw(|f| view::render(f, &mut a)).unwrap();
            let b = term.backend().buffer();
            let rows: Vec<String> = (0..24)
                .map(|y| (0..width).map(|x| b[(x, y)].symbol()).collect())
                .collect();
            let text = rows.join("\n");
            assert!(
                text.contains("Thinking") && text.contains("F3 full text"),
                "{text}"
            );
            assert!(
                text.contains("First step")
                    && text.contains("Fifth…")
                    && !text.contains("Final note")
            );
            assert!(text.contains("The answer") && !text.contains("**"));
            let y = rows.iter().position(|r| r.contains("First step")).unwrap() as u16;
            let x = if width < 50 { 4 } else { 5 };
            let color = b[(x, y)].fg;
            use ratatui::style::Modifier;
            assert!(
                b[(x, y)]
                    .modifier
                    .contains(Modifier::ITALIC | Modifier::BOLD)
            );
            assert!(b[(x + 6, y)].modifier.contains(Modifier::ITALIC));
            assert!(!b[(x - 3, y)].modifier.contains(Modifier::ITALIC));
            let answer = rows.iter().position(|r| r.contains("The answer")).unwrap() as u16;
            assert!(!b[(x, answer)].modifier.contains(Modifier::ITALIC));
            assert_ne!(color, view::SUB);
            assert_ne!(color, view::accent(&a.b.settings));
        }
        a.b.settings
            .palette
            .insert("thinking".into(), "#c3a9ed".into());
        let colored = |cell: &ratatui::buffer::Cell| {
            cell.symbol() == "F"
                && cell.modifier.contains(ratatui::style::Modifier::ITALIC)
                && cell.fg == ratatui::style::Color::Rgb(195, 169, 237)
        };
        let mut term = Terminal::new(TestBackend::new(80, 28)).unwrap();
        term.draw(|f| view::render(f, &mut a)).unwrap();
        assert!(term.backend().buffer().content.iter().any(colored));
        a.command("/transcript".into()).unwrap();
        let body = screen(&mut a, 80, 28);
        assert!(
            body.contains("First step") && body.contains("Final note") && !body.contains("**"),
            "{body}"
        );
        let mut term = Terminal::new(TestBackend::new(80, 28)).unwrap();
        term.draw(|f| view::render(f, &mut a)).unwrap();
        let b = term.backend().buffer();
        assert!(b.content.iter().any(colored));
    }
    #[test]
    fn tool_activity_has_one_gap_and_a_visible_memory_receipt() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        let mut term = Terminal::new(TestBackend::new(84, 28)).unwrap();
        a.event(Event::Tool("read_file".into(), "Cargo.toml".into()));
        term.draw(|f| view::render(f, &mut a)).unwrap();
        a.event(Event::Result("read_file".into(), "file preview".into()));
        a.event(Event::Tool("list_directory".into(), "src".into()));
        a.event(Event::Result(
            "list_directory".into(),
            "directory preview".into(),
        ));
        a.command("/remember Use cargo test for this project".into())
            .unwrap();
        a.event(Event::Notice("Checking results".into()));
        a.event(Event::Text("Verification complete.".into()));
        term.draw(|f| view::render(f, &mut a)).unwrap();
        let b = term.backend().buffer();
        let rows: Vec<String> = (0..28)
            .map(|y| {
                (0..84)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim()
                    .to_string()
            })
            .collect();
        let row = |needle: &str| {
            rows.iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("missing {needle} in {rows:?}"))
        };
        let first = row("read_file");
        assert_eq!(row("file preview"), first + 1);
        assert_eq!(row("list_directory"), first + 3);
        assert_eq!(row("directory preview"), first + 4);
        assert_eq!(row("Use cargo test"), first + 6);
        assert_eq!(row("Saved to workspace memory"), first + 7);
        assert_eq!(row("Checking results"), first + 10);
        assert_eq!(row("Verification complete."), first + 14);
        for n in [2, 5, 8, 9, 11, 12] {
            assert!(rows[first + n].is_empty());
        }
    }
    #[test]
    fn header_and_footer_leave_space_without_shrinking_the_draft() {
        use ratatui::{Terminal, backend::TestBackend};
        let (_dir, mut a) = fixture();
        a.command("/model ollama:alpha".into()).unwrap();
        a.title = "界".repeat(100);
        for (w, h, inset, footer) in [(22, 7, 1, 6), (38, 40, 1, 38), (100, 30, 2, 28)] {
            for mode in [Composer::Compact, Composer::Write] {
                a.composer = mode;
                let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
                t.draw(|f| view::render(f, &mut a)).unwrap();
                let buf = t.backend().buffer();
                assert_eq!(buf[(inset, 1)].symbol(), "◆");
                assert_eq!(buf[(w - inset - 1, 1)].symbol(), "a");
                assert_ne!(buf[(inset, footer)].symbol(), " ");
                for y in [1, footer] {
                    for x in 0..inset {
                        assert_eq!(buf[(x, y)].symbol(), " ");
                        assert_eq!(buf[(w - x - 1, y)].symbol(), " ");
                    }
                }
                if h >= 24 {
                    assert!((0..w).all(|x| buf[(x, h - 1)].symbol() == " "));
                }
                assert_eq!(buf[(0, footer - 2)].symbol(), "▎");
            }
        }
    }
    #[test]
    fn black_background_edge_to_edge_and_wheel_stays_inside() {
        use event::{MouseEvent, MouseEventKind::*};
        use ratatui::{Terminal, backend::TestBackend, style::Color};
        let (_dir, mut a) = fixture();
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        a.log.push(("Ultron".into(), "line\n\n".repeat(45)));
        t.draw(|f| view::render(f, &mut a)).unwrap();
        let buf = t.backend().buffer();
        assert_eq!(buf[(0, 0)].bg, Color::Rgb(0, 0, 0));
        assert_eq!(buf[(79, 0)].bg, Color::Rgb(0, 0, 0));
        assert_eq!(buf[(0, 20)].symbol(), "▎");
        assert_ne!(buf[(77, 1)].symbol(), " ");
        for kind in [ScrollUp, ScrollDown] {
            for _ in 0..200 {
                a.mouse(MouseEvent {
                    kind,
                    column: 2,
                    row: 5,
                    modifiers: M::NONE,
                });
            }
            t.draw(|f| view::render(f, &mut a)).unwrap();
            assert!(a.scroll < 200);
            assert_eq!(a.scroll == 0, kind == ScrollDown);
        }
    }
}
