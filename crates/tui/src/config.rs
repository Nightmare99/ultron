//! Settings navigation. Drafts use the same editor as model and theme settings.
use crate::{
    settings::Editor,
    view::{
        FG, GOOD, RED, SUB, SURFACE, accent, center_rows, dialog_bounds, dialog_hint, draw,
        shortcuts,
    },
};
use Section::*;
use anyhow::{Context, Result, ensure};
use crossterm::event::KeyCode as K;
use ratatui::{prelude::*, widgets::Block};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use ultron_core::{Backend, Settings, builtin_tools};

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Models,
    Accounts,
    Appearance,
    Agent,
    Specialists,
    Tools,
    Shell,
    Servers,
    Updates,
    Logging,
}
const MENU: &[(Section, &str, &str)] = &[
    (
        Models,
        "Models",
        "Default model, reasoning effort and endpoints",
    ),
    (
        Accounts,
        "Accounts",
        "Sign in, refresh or disconnect · F10 account limits",
    ),
    (Appearance, "Appearance", "Colors, logo, title and motion"),
    (
        Agent,
        "Conversation",
        "Turn limits, compaction and shell timing",
    ),
    (
        Specialists,
        "Subagents",
        "Concurrency, timeouts and token limits",
    ),
    (Tools, "Tools", "Enable or disable built-in tools"),
    (
        Shell,
        "Shell rules",
        "Block commands containing specific text",
    ),
    (
        Servers,
        "MCP servers",
        "Local processes and remote connections",
    ),
    (Updates, "Updates", "Enter toggles startup release checks"),
    (
        Logging,
        "Logging",
        "Diagnostic level, file size and retention",
    ),
];
pub(super) const PROVIDERS: [(&str, &str, &str); 3] = [
    ("chatgpt", "OpenAI · ChatGPT", "/openai-login"),
    ("copilot", "GitHub Copilot", "/copilot-login"),
    (
        "antigravity",
        "Google Antigravity · unofficial",
        "/antigravity-login",
    ),
];
fn on(v: bool) -> String {
    if v { "on" } else { "off" }.into()
}
pub(super) fn connected(b: &Backend, key: &str) -> bool {
    b.store.home.join(format!("{key}.json")).is_file()
}
fn number(v: &str, label: &str, min: usize, max: usize) -> Result<usize> {
    let n = v
        .trim()
        .parse::<usize>()
        .with_context(|| format!("Enter a number for {label}"))?;
    ensure!((min..=max).contains(&n), "{label} must be in {min}–{max}");
    Ok(n)
}
impl Section {
    pub fn title(self) -> &'static str {
        MENU.iter().find(|m| m.0 == self).unwrap().1
    }
    pub fn labels(self) -> &'static [&'static str] {
        match self {
            Agent => &[
                "Max turns",
                "Fallback bytes",
                "Compact at (%)",
                "Keep recent turns",
                "Summary model",
                "Background after (s)",
            ],
            Specialists => &[
                "Parallel agents",
                "Timeout (s)",
                "Token budget",
                "Failure limit",
            ],
            Logging => &["Enabled", "Level", "File size (MB)", "Backups"],
            Shell => &["Blocked text"],
            Servers => &[
                "Name",
                "Enabled",
                "Transport",
                "Command or URL",
                "Arguments",
                "Env or headers",
            ],
            _ => unreachable!(),
        }
    }
    pub fn hint(self, field: usize) -> &'static str {
        match self {
            Agent => [
                "Maximum model rounds per request",
                "Full history budget in bytes for unknown windows",
                "50–99% of the window or history budget",
                "1–20 turns, subject to available space",
                "← → choose a model. Summaries send history to its provider.",
                "Move long shell commands to the background. 0 disables.",
            ][field],
            Specialists => "Limits apply to new subagents.",
            Logging => "Local metadata only   ·   1–100 MB per file   ·   0–10 backups",
            Shell => "Block matching command fragments, including in YOLO mode.",
            Servers => match field {
                4 => r#"stdio only · JSON array, e.g. ["--port","8000"]"#,
                5 => r#"JSON object of strings · stored locally in plain text"#,
                _ => "stdio uses a command. HTTP and SSE use a URL.",
            },
            _ => "",
        }
    }
    pub fn options(self, i: usize) -> Vec<&'static str> {
        match (self, i) {
            (Logging, 0) | (Servers, 1) => vec!["on", "off"],
            (Logging, 1) => vec!["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"],
            (Servers, 2) => vec!["stdio", "http", "sse"],
            _ => vec![],
        }
    }
    pub fn draft(self, s: &Settings, old: Option<&str>) -> Vec<String> {
        match self {
            Agent => vec![
                s.max_turns.to_string(),
                s.compact_bytes.to_string(),
                s.compact_percent.to_string(),
                s.keep_recent_turns.to_string(),
                s.compaction_model.clone(),
                s.foreground_promote_after_seconds.to_string(),
            ],
            Specialists => {
                let a = &s.subagents;
                vec![
                    a.max_concurrent.to_string(),
                    a.timeout_seconds.to_string(),
                    a.max_tokens.to_string(),
                    a.repeated_failure_limit.to_string(),
                ]
            }
            Logging => {
                let l = &s.logging;
                vec![
                    on(l.enabled),
                    l.level.clone(),
                    l.max_file_size_mb.to_string(),
                    l.backup_count.to_string(),
                ]
            }
            Shell => vec![old.unwrap_or_default().into()],
            Servers => {
                let cfg = old.and_then(|n| s.mcp.get(n)).unwrap_or(&Value::Null);
                let remote = cfg["url"].is_string();
                let transport = if !remote {
                    "stdio"
                } else if cfg["transport"] == "sse" {
                    "sse"
                } else {
                    "http"
                };
                let endpoint = if remote { "url" } else { "command" };
                let vars = if remote { "headers" } else { "env" };
                vec![
                    old.unwrap_or_default().into(),
                    on(cfg["enabled"] != false),
                    transport.into(),
                    cfg[endpoint].as_str().unwrap_or_default().into(),
                    cfg.get("args").unwrap_or(&json!([])).to_string(),
                    cfg.get(vars).unwrap_or(&json!({})).to_string(),
                ]
            }
            _ => unreachable!(),
        }
    }
    pub fn save(self, s: &mut Settings, old: Option<&str>, v: &[String]) -> Result<()> {
        let n = |i: usize, min, max| number(&v[i], self.labels()[i], min, max);
        match self {
            Agent => {
                s.max_turns = n(0, 1, usize::MAX)?;
                s.compact_bytes = n(1, 1, usize::MAX)?;
                s.compact_percent = n(2, 50, 99)?;
                s.keep_recent_turns = n(3, 1, 20)?;
                s.compaction_model = v[4].clone();
                s.foreground_promote_after_seconds = n(5, 0, usize::MAX)? as u64;
            }
            Specialists => {
                let a = &mut s.subagents;
                a.max_concurrent = n(0, 1, 128)?;
                a.timeout_seconds = n(1, 1, u32::MAX as usize)? as u64;
                a.max_tokens = n(2, 1, usize::MAX)? as u64;
                a.repeated_failure_limit = n(3, 1, usize::MAX)?;
            }
            Logging => {
                let l = &mut s.logging;
                l.enabled = v[0] == "on";
                l.level = v[1].clone();
                l.max_file_size_mb = n(2, 1, 100)? as u64;
                l.backup_count = n(3, 0, 10)?;
            }
            Shell => {
                ensure!(!v[0].trim().is_empty(), "Enter a command fragment");
                ensure!(
                    old == Some(&v[0]) || !s.blocked_commands.contains(&v[0]),
                    "Rule already exists"
                );
                if let Some(key) = old {
                    *s.blocked_commands
                        .iter_mut()
                        .find(|r| *r == key)
                        .context("Rule has changed")? = v[0].clone()
                } else {
                    s.blocked_commands.push(v[0].clone())
                }
            }
            Servers => {
                let name = v[0].trim();
                ensure!(
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
                    "Use letters, digits, _ or - for the server name"
                );
                ensure!(
                    old == Some(name) || !s.mcp.contains_key(name),
                    "Server already exists"
                );
                let endpoint = v[3].trim();
                ensure!(!endpoint.is_empty(), "Enter a command or URL");
                let vars: BTreeMap<String, String> =
                    serde_json::from_str(&v[5]).context("Use a JSON object with string values")?;
                let args: Vec<String> =
                    serde_json::from_str(&v[4]).context("Use a JSON array of strings")?;
                let mut cfg = if v[2] == "stdio" {
                    json!({"command":endpoint,"args":args,"env":vars})
                } else {
                    ensure!(args.is_empty(), "Remove arguments for a remote server");
                    ensure!(
                        endpoint.starts_with("https://") || endpoint.starts_with("http://"),
                        "Enter an HTTP or HTTPS URL"
                    );
                    json!({"url":endpoint,"transport":v[2],"headers":vars})
                };
                cfg["enabled"] = json!(v[1] == "on");
                if let Some(key) = old {
                    let prev = s.mcp.remove(key).context("Server has changed")?;
                    if let Some(fields) = prev.as_object() {
                        for (key, value) in fields {
                            if !matches!(
                                key.as_str(),
                                "command"
                                    | "args"
                                    | "env"
                                    | "url"
                                    | "transport"
                                    | "headers"
                                    | "enabled"
                            ) {
                                cfg[key] = value.clone();
                            }
                        }
                    }
                }
                s.mcp.insert(name.into(), cfg);
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
pub enum Action {
    Stay,
    Close,
    Edit(Editor),
    Launch(String),
}
#[derive(Default)]
pub struct Preferences {
    menu: usize,
    inside: bool,
    row: usize,
    confirm: bool,
    error: String,
}
impl Preferences {
    pub fn accounts() -> Self {
        Self {
            menu: MENU.iter().position(|(s, _, _)| *s == Accounts).unwrap(),
            inside: true,
            ..Default::default()
        }
    }
    fn items(&self, b: &Backend) -> Vec<(String, String)> {
        let s = &b.settings;
        if !self.inside {
            return MENU
                .iter()
                .map(|(section, label, _)| {
                    (
                        (*label).into(),
                        match section {
                            Models if !b.has_model() => "Choose a model".into(),
                            Models => b.model.clone(),
                            Accounts => format!(
                                "{} connected",
                                PROVIDERS.iter().filter(|p| connected(b, p.0)).count()
                            ),
                            Appearance => s.theme.clone(),
                            Agent => format!(
                                "{}% · keep {} turns",
                                s.compact_percent, s.keep_recent_turns
                            ),
                            Specialists => format!("{} parallel", s.subagents.max_concurrent),
                            Tools => format!(
                                "{} enabled",
                                builtin_tools()
                                    .filter(|t| !s.disabled_tools.iter().any(|n| n == t))
                                    .count()
                            ),
                            Shell => format!("{} blocked", s.blocked_commands.len()),
                            Servers => format!("{} configured", s.mcp.len()),
                            Updates => on(s.check_updates),
                            Logging => {
                                if s.logging.enabled {
                                    s.logging.level.clone()
                                } else {
                                    "off".into()
                                }
                            }
                        },
                    )
                })
                .collect();
        }
        match MENU[self.menu].0 {
            Accounts => PROVIDERS
                .iter()
                .map(|(key, label, _)| {
                    (
                        (*label).into(),
                        if connected(b, key) {
                            "connected"
                        } else {
                            "sign in"
                        }
                        .into(),
                    )
                })
                .collect(),
            Tools => builtin_tools()
                .map(|tool| (tool.into(), on(!s.disabled_tools.iter().any(|n| n == tool))))
                .collect(),
            Shell => s
                .blocked_commands
                .iter()
                .map(|v| (v.clone(), String::new()))
                .collect(),
            Servers => s
                .mcp
                .iter()
                .map(|(k, v)| (k.clone(), on(v["enabled"] != false)))
                .collect(),
            _ => unreachable!(),
        }
    }
    pub fn key(&mut self, b: &mut Backend, k: K, busy: bool) -> Action {
        if busy
            && self.inside
            && !matches!(
                k,
                K::Esc
                    | K::Left
                    | K::Home
                    | K::End
                    | K::Up
                    | K::Down
                    | K::Tab
                    | K::BackTab
                    | K::PageUp
                    | K::PageDown
            )
        {
            // Shell and server forms are also useful as read-only inspectors.
            if !matches!(MENU[self.menu].0, Shell | Servers)
                || !matches!(k, K::Enter | K::Char('e'))
            {
                return Action::Stay;
            }
        }
        self.error.clear();
        match self.handle(b, k) {
            Ok(a) => a,
            Err(e) => {
                self.error = e.to_string();
                Action::Stay
            }
        }
    }
    fn handle(&mut self, b: &mut Backend, k: K) -> Result<Action> {
        let items = self.items(b);
        let section = MENU[self.menu].0;
        let index = if self.inside {
            &mut self.row
        } else {
            &mut self.menu
        };
        let last = items.len().saturating_sub(1);
        *index = (*index).min(last);
        if self.confirm {
            self.confirm = false;
            if k != K::Char('y') {
                return Ok(Action::Stay);
            }
            let key = &items[self.row].0;
            let mut s = b.store.settings()?;
            match section {
                Accounts => {
                    b.logout(PROVIDERS[self.row].0)?;
                    return Ok(Action::Stay);
                }
                Servers => {
                    s.mcp.remove(key);
                }
                Shell => s.blocked_commands.retain(|v| v != key),
                _ => unreachable!(),
            }
            b.store.configure(&s)?;
            b.settings = s;
            self.row = self.row.min(last.saturating_sub(1));
            return Ok(Action::Stay);
        }
        match k {
            K::Esc | K::Left => {
                if self.inside {
                    self.inside = false
                } else {
                    return Ok(Action::Close);
                }
            }
            K::Home => *index = 0,
            K::End => *index = last,
            K::Up | K::BackTab | K::PageUp => {
                *index = index.saturating_sub(if k == K::PageUp { 8 } else { 1 })
            }
            K::Down | K::Tab | K::PageDown => {
                *index = (*index + if k == K::PageDown { 8 } else { 1 }).min(last)
            }
            K::Enter | K::Right | K::Char(' ') if !self.inside && section == Updates => {
                let mut settings = b.store.settings()?;
                settings.check_updates = !settings.check_updates;
                b.store.configure(&settings)?;
                b.settings = settings;
            }
            K::Enter | K::Right if !self.inside => match section {
                Models => return Ok(Action::Edit(Editor::models(b))),
                Appearance => return Ok(Action::Edit(Editor::appearance(b))),
                Agent | Specialists | Logging => {
                    return Ok(Action::Edit(Editor::form(b, section, None)));
                }
                _ => {
                    self.inside = true;
                    self.row = 0;
                }
            },
            _ if !self.inside => {}
            K::Char('a') if matches!(section, Shell | Servers) => {
                return Ok(Action::Edit(Editor::form(b, section, None)));
            }
            _ if items.is_empty() => {}
            K::Char('d') if matches!(section, Shell | Servers | Accounts) => self.confirm = true,
            K::Enter | K::Char('r') if section == Accounts => {
                let (provider, _, login) = PROVIDERS[self.row];
                return Ok(Action::Launch(if k == K::Enter {
                    login.into()
                } else {
                    format!("/refresh {provider}")
                }));
            }
            K::Enter | K::Char(' ')
                if section == Tools || section == Servers && k == K::Char(' ') =>
            {
                let name = &items[self.row].0;
                let mut s = b.store.settings()?;
                if section == Servers {
                    let cfg = s.mcp.get_mut(name).context("Server has changed")?;
                    ensure!(cfg.is_object(), "Edit the server first");
                    cfg["enabled"] = json!(cfg["enabled"] == false);
                } else if s.disabled_tools.contains(name) {
                    s.disabled_tools.retain(|t| t != name)
                } else {
                    s.disabled_tools.push(name.clone())
                }
                b.store.configure(&s)?;
                b.settings = s;
            }
            K::Enter | K::Char('e') if matches!(section, Shell | Servers) => {
                return Ok(Action::Edit(Editor::form(
                    b,
                    section,
                    Some(items[self.row].0.clone()),
                )));
            }
            _ => {}
        }
        Ok(Action::Stay)
    }
    pub fn render(&self, f: &mut Frame, b: &Backend, busy: bool) {
        let c = accent(&b.settings);
        let items = self.items(b);
        let (section, label, hint) = MENU[self.menu];
        let index = if self.inside { self.row } else { self.menu };
        let bounds = dialog_bounds(f.area(), 58);
        // Reserve the same hint space across rows to avoid shifting the selection.
        let hint_rows = if bounds.width < 47 && bounds.height >= 12 {
            2
        } else {
            1
        };
        let overhead = 4 + hint_rows;
        let gaps = items.len().saturating_sub(1);
        let step = if (!self.inside || section == Accounts)
            && gaps * 2 + 1 + overhead <= bounds.height as usize
        {
            2
        } else {
            1
        };
        let area = center_rows(bounds, gaps * step + 1 + overhead);
        let (x, top, w) = (area.x, area.y, area.width);
        let cap = area.height as usize - overhead;
        let start = (index + 1).saturating_sub(cap);
        let title = if self.inside {
            format!("Settings   /   {label}")
        } else {
            "Settings".into()
        };
        draw(f, x + 2, top, w - 3, &title, c);
        let page = format!("{} / {}", (index + 1).min(items.len()), items.len());
        let room = w.saturating_sub(title.len() as u16 + 6);
        if page.len() <= room as usize {
            f.render_widget(
                Line::from(page).right_aligned().fg(SUB),
                Rect::new(area.right() - room - 2, top, room, 1),
            );
        }
        if items.is_empty() {
            draw(
                f,
                x + 2,
                top + 2,
                w - 3,
                if busy {
                    "No entries"
                } else {
                    "a   Add first entry"
                },
                SUB,
            )
        }
        for (i, (key, val)) in items.iter().enumerate().skip(start).take(cap) {
            let active = i == index;
            let y = top + 2 + ((i - start) * step) as u16;
            if active {
                f.render_widget(Block::default().bg(SURFACE), Rect::new(x, y, w, 1));
                draw(f, x, y, 1, "▎", c)
            }
            let split = if val.is_empty() {
                w
            } else if !self.inside {
                (w / 2).clamp(13, 24)
            } else {
                w.saturating_sub(if section == Accounts { 12 } else { 6 })
            };
            let key = if self.inside && section == Accounts && split < 33 {
                match PROVIDERS[i].0 {
                    "antigravity" if split >= 27 => "Antigravity · unofficial",
                    "antigravity" => "Antigravity",
                    "chatgpt" if split < 19 => "OpenAI",
                    _ => key,
                }
            } else {
                key
            };
            draw(f, x + 2, y, split - 3, key, if active { c } else { FG });
            if split < w {
                draw(
                    f,
                    x + split,
                    y,
                    w - split - 1,
                    val,
                    if matches!(val.as_str(), "on" | "connected") {
                        GOOD
                    } else {
                        SUB
                    },
                )
            }
        }
        let actions: &[&str] = match (self.confirm, self.inside, section) {
            (true, _, Accounts) => &["Disconnect?   y confirm   Esc cancel", "y disconnect  Esc"],
            (true, _, _) => &["Delete?   y confirm   Esc cancel", "y delete  Esc"],
            (_, false, _) => &[
                "↑ ↓ choose    Enter open    Esc close",
                "↑↓ move  ↵ open  Esc close",
                "↑↓  ↵ open  Esc",
            ],
            (_, _, Accounts) => &[
                "Enter sign in   r refresh   d disconnect   Esc back",
                "↵ sign in  r refresh  d disconnect  Esc",
                "↵ sign in  r d  Esc",
            ],
            (_, _, Tools) => &["Space toggle   Esc back", "Space toggle  Esc"],
            (_, _, Servers) => &[
                "a add   e edit   Space toggle   d delete   Esc back",
                "a add  e edit  Space  d delete  Esc",
                "a e d  Space  Esc",
            ],
            _ => &[
                "a add   e edit   d delete   Esc back",
                "a add  e edit  d delete  Esc",
                "a add  e edit  Esc",
            ],
        };
        dialog_hint(
            f,
            Rect::new(
                x + 2,
                area.bottom() - 1 - hint_rows as u16,
                w - 3,
                hint_rows as u16,
            ),
            if busy && self.inside {
                if matches!(section, Shell | Servers) && !items.is_empty() {
                    "Enter inspects the selected entry"
                } else {
                    "Changes unlock when the run ends"
                }
            } else if section == Accounts && self.error.is_empty() {
                "F10 shows account limits and credits"
            } else if busy && !matches!(section, Appearance | Updates) {
                "Read only during this run"
            } else if self.error.is_empty() {
                hint
            } else {
                &self.error
            },
            if self.error.is_empty() { SUB } else { RED },
        );
        if busy && self.inside {
            crate::view::running_hint(f, x + 2, area.bottom() - 1, w - 3, false);
            return;
        }
        draw(
            f,
            x + 2,
            area.bottom() - 1,
            w - 3,
            shortcuts(w - 3, actions),
            if self.confirm { RED } else { c },
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn server_drafts_round_trip_and_validate_before_replacing() {
        let mut s = Settings::default();
        let mut v = Servers.draft(&s, None);
        v[0] = "example".into();
        v[3] = "node".into();
        v[4] = r#"["server.js"]"#.into();
        Servers.save(&mut s, None, &v).unwrap();
        assert_eq!(Servers.draft(&s, Some("example")), v);
        v[5] = "invalid".into();
        assert!(Servers.save(&mut s, Some("example"), &v).is_err());
        assert_eq!(s.mcp["example"]["command"], "node");
    }
}
