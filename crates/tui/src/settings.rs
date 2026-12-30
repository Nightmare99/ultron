//! Terminal settings, with drafts that are saved only on confirmation.
use crate::config::{PROVIDERS as ACCOUNTS, Section};
use crate::view::{
    FG, GOOD, RED, SUB, SURFACE, accent, center_rows, color, dialog_bounds, dialog_hint, draw,
    shortcuts,
};
use anyhow::{Context, Result, ensure};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use ratatui::{prelude::*, widgets::Block};
use ultron_core::{Backend, ModelOptions};
use unicode_width::UnicodeWidthStr;

const PROVIDERS: &str = "chatgpt copilot antigravity openai responses azure anthropic ollama";
const THEMES: &str = "cyan glacier moss violet amber ember";
const MODEL_FIELDS: &[&str] = &[
    "Provider",
    "Model ID",
    "Alias",
    "Effort",
    "API base URL",
    "Key env variable",
    "Input tokens",
    "Output tokens",
    "Timeout (s)",
    "Temperature",
    "Copilot API mode",
    "Input $/M",
    "Output $/M",
    "Cache read $/M",
    "Cache write $/M",
];
const PALETTE_KEYS: &[&str] = &[
    "text",
    "secondary",
    "thinking",
    "panel",
    "added",
    "removed",
    "notification",
];
const LOOK_FIELDS: &[&str] = &[
    "Accent",
    "Logo color",
    "Logo",
    "Title",
    "Motion",
    "Text",
    "Secondary text",
    "Thinking",
    "Panel",
    "Additions",
    "Deletions",
    "Notification bg",
];
#[derive(PartialEq)]
enum Mode {
    Form(Section),
    List,
    Model,
    Appearance,
    Delete,
}
pub enum Action {
    Close,
    Changed,
    Launch(String),
    Stay,
}
pub struct Editor {
    mode: Mode,
    items: Vec<String>,
    selected: usize,
    field: usize,
    values: Vec<String>,
    original: Option<String>,
    cursor: usize,
    error: String,
    levels: Vec<String>,
    filter: Option<String>,
    all: Vec<String>,
}
fn optional<T: ToString>(n: Option<T>) -> String {
    n.map(|v| v.to_string()).unwrap_or_default()
}
fn number<T: std::str::FromStr>(s: &str, name: &str) -> Result<Option<T>> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(
        s.trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Invalid {name}"))?,
    ))
}
impl Editor {
    pub fn form(b: &Backend, section: Section, old: Option<String>) -> Self {
        let mut e = Self::models(b);
        e.mode = Mode::Form(section);
        e.values = section.draft(&b.settings, old.as_deref());
        e.original = old;
        e.end();
        e
    }
    pub fn models(b: &Backend) -> Self {
        let items = b.models();
        let selected = items.iter().position(|v| v == &b.model).unwrap_or(0);
        Self {
            all: items.clone(),
            items,
            selected,
            field: 0,
            values: vec![],
            original: None,
            cursor: 0,
            error: String::new(),
            mode: Mode::List,
            levels: vec![],
            filter: None,
        }
    }
    pub fn appearance(b: &Backend) -> Self {
        let mut e = Self::models(b);
        let s = &b.settings;
        e.mode = Mode::Appearance;
        e.values = vec![
            s.theme.clone(),
            s.logo_color.clone(),
            s.logo.clone(),
            s.banner.clone().unwrap_or_default(),
            if s.motion { "on" } else { "off" }.into(),
        ];
        e.values.extend(
            PALETTE_KEYS
                .iter()
                .map(|k| s.palette.get(*k).cloned().unwrap_or_default()),
        );
        e.end();
        e
    }
    pub fn edit(&mut self, b: &Backend, new: bool) {
        let key = if new {
            ""
        } else {
            let Some(k) = self.items.get(self.selected) else {
                return;
            };
            k.as_str()
        };
        let s = &b.settings;
        let target = s.models.get(key).map_or(key, String::as_str);
        let (p, id) = target.split_once(':').unwrap_or(("openai", target));
        let alias = if s.models.contains_key(key) { key } else { "" };
        let opts = s.options.get(key).cloned().unwrap_or_default();
        self.original = (!new).then(|| key.into());
        self.values = vec![
            p.into(),
            id.into(),
            alias.into(),
            s.effort.get(key).cloned().unwrap_or("default".into()),
            opts.base_url,
            opts.key_env,
            optional(opts.max_input_tokens),
            optional(opts.max_tokens),
            optional(opts.timeout),
            optional(opts.temperature),
            if opts.endpoint.is_empty() {
                "auto".into()
            } else {
                opts.endpoint
            },
            optional(opts.cost_input),
            optional(opts.cost_output),
            optional(opts.cost_cache_read),
            optional(opts.cost_cache_creation),
        ];
        self.levels = b.store.efforts(target);
        self.field = if new { 0 } else { 3 };
        self.mode = Mode::Model;
        self.end();
    }
    fn end(&mut self) {
        self.cursor = self.values[self.field].len()
    }
    // The backing indices are stable for validation and saving. Navigation
    // and layout both use this ordered list of visible fields.
    fn fields(&self) -> Vec<usize> {
        (0..self.values.len())
            .filter(|&i| self.mode != Mode::Model || i != 10 || self.values[0] == "copilot")
            .collect()
    }
    fn options(&self) -> Vec<&str> {
        match (&self.mode, self.field) {
            (Mode::Form(Section::Agent), 4) => std::iter::once("")
                .chain(self.all.iter().map(String::as_str))
                .collect(),
            (Mode::Form(s), i) => s.options(i),
            (Mode::Model, 0) => PROVIDERS.split_whitespace().collect(),
            (Mode::Model, 3) => self.levels.iter().map(String::as_str).collect(),
            (Mode::Model, 10) => vec!["auto", "chat", "responses"],
            (Mode::Appearance, 0) => THEMES.split_whitespace().collect(),
            (Mode::Appearance, 1) => std::iter::once("accent")
                .chain(THEMES.split_whitespace())
                .collect(),
            (Mode::Appearance, 2) => vec!["face", "off"],
            (Mode::Appearance, 4) => vec!["on", "off"],
            _ => vec![],
        }
    }
    fn fixed(&self) -> bool {
        if let Mode::Form(_) = self.mode {
            return !self.options().is_empty();
        }
        matches!(
            (&self.mode, self.field),
            (Mode::Model, 0 | 3 | 10) | (Mode::Appearance, 4)
        )
    }
    fn search(&mut self) {
        let query = self.filter.as_deref().unwrap_or("").to_lowercase();
        self.items = self
            .all
            .iter()
            .filter(|x| x.to_lowercase().contains(&query))
            .cloned()
            .collect();
        self.selected = 0;
    }
    pub fn paste(&mut self, text: &str) {
        let clean = text.trim().replace(['\n', '\r'], "");
        if self.setup() {
            return;
        }
        if self.mode == Mode::List {
            self.filter.get_or_insert_default().push_str(&clean);
            self.search()
        } else if !self.fixed() && self.mode != Mode::Delete {
            self.values[self.field].insert_str(self.cursor, &clean);
            self.cursor += clean.len();
        }
    }
    fn save(&self, b: &mut Backend) -> Result<Action> {
        let mut s = b.store.settings()?;
        let v = &self.values;
        match self.mode {
            Mode::Form(section) => section.save(&mut s, self.original.as_deref(), v)?,
            Mode::Appearance => {
                ensure!(color(&v[0]).is_some(), "Use a named theme or #RRGGBB");
                ensure!(
                    v[1] == "accent" || color(&v[1]).is_some(),
                    "Invalid logo color"
                );
                if !matches!(v[2].as_str(), "face" | "off") {
                    crate::view::load_logo(&v[2])?;
                }
                s.theme = v[0].clone();
                s.logo_color = v[1].clone();
                s.logo = v[2].clone();
                s.banner = (!v[3].is_empty()).then(|| v[3].clone());
                s.motion = v[4] == "on";
                for (k, value) in PALETTE_KEYS.iter().zip(&v[5..]) {
                    if value.is_empty() {
                        s.palette.remove(*k);
                    } else {
                        ensure!(color(value).is_some(), "Invalid color for {k}");
                        s.palette.insert(k.to_string(), value.clone());
                    }
                }
            }
            Mode::Delete => {
                let key = self.items.get(self.selected).context("Select a model")?;
                let discovered = b.store.models().contains(key);
                ensure!(
                    s.models.contains_key(key)
                        || s.options.contains_key(key)
                        || s.effort.contains_key(key)
                        || (&s.model == key && !discovered),
                    "No local settings to delete"
                );
                s.models.remove(key);
                s.options.remove(key);
                s.effort.remove(key);
                if s.compaction_model == *key && !discovered {
                    s.compaction_model.clear();
                }
                if &s.model == key && !discovered {
                    s.model.clear();
                }
            }
            Mode::List => {
                b.select_model(self.items.get(self.selected).context("Select a model")?)?;
                return Ok(Action::Changed);
            }
            Mode::Model => {
                let provider = &v[0];
                let name = v[1].trim();
                let alias = v[2].trim();
                ensure!(
                    !name.is_empty() && !name.contains(char::is_whitespace),
                    "Enter a model ID"
                );
                ensure!(
                    !alias.contains(':') && !alias.contains(['\n', '\r']),
                    "Use an alias without a colon"
                );
                let target = format!("{provider}:{name}");
                let key = if alias.is_empty() {
                    target.clone()
                } else {
                    alias.into()
                };
                ensure!(
                    self.original.as_ref() == Some(&key) || !s.models.contains_key(&key),
                    "Alias already exists"
                );
                let levels = b.store.efforts(&target);
                ensure!(levels.contains(&v[3]), "Select a supported effort");
                let rate = |index: usize| -> Result<Option<f64>> {
                    let value = number::<f64>(&v[index], MODEL_FIELDS[index])?;
                    ensure!(
                        value.is_none_or(|v| v.is_finite() && v >= 0.),
                        "Use a non-negative USD price per million tokens"
                    );
                    Ok(value)
                };
                let options = ModelOptions {
                    base_url: v[4].trim().into(),
                    key_env: v[5].trim().into(),
                    max_input_tokens: number(&v[6], "context length")?,
                    max_tokens: number(&v[7], "output limit")?,
                    timeout: number(&v[8], "timeout")?,
                    temperature: number(&v[9], "temperature")?,
                    endpoint: if provider == "copilot" {
                        v[10].clone()
                    } else {
                        String::new()
                    },
                    cost_input: rate(11)?,
                    cost_output: rate(12)?,
                    cost_cache_read: rate(13)?,
                    cost_cache_creation: rate(14)?,
                };
                ensure!(
                    options.max_input_tokens != Some(0) && options.max_tokens != Some(0),
                    "Token limits must be positive"
                );
                ensure!(
                    options.temperature.is_none_or(|x| (0.0..=2.0).contains(&x)),
                    "Temperature must be between 0 and 2"
                );
                ensure!(
                    options
                        .key_env
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_'),
                    "Use an environment variable name, never paste a key"
                );
                if matches!(provider.as_str(), "chatgpt" | "copilot" | "antigravity") {
                    ensure!(
                        options.base_url.is_empty() && options.key_env.is_empty(),
                        "Account models use their signed-in provider"
                    );
                }
                if !options.base_url.is_empty() {
                    ensure!(
                        options.base_url.starts_with("https://")
                            || options.base_url.starts_with("http://"),
                        "Use an HTTP(S) base URL"
                    );
                    ensure!(
                        provider == "ollama" || !options.key_env.is_empty(),
                        "Specify a key environment variable for custom hosts"
                    );
                }
                if let Some(old) = &self.original
                    && *old != key
                {
                    if &s.compaction_model == old {
                        s.compaction_model = key.clone();
                    }
                    s.models.remove(old);
                    s.options.remove(old);
                    s.effort.remove(old);
                }
                if !alias.is_empty() {
                    s.models.insert(key.clone(), target);
                }
                if v[3] == "default" {
                    s.effort.remove(&key);
                } else {
                    s.effort.insert(key.clone(), v[3].clone());
                }
                s.options.insert(key.clone(), options);
                s.model = key;
            }
        }
        b.store.configure(&s)?;
        if !matches!(self.mode, Mode::Appearance | Mode::Form(_)) {
            b.model = s.model.clone()
        }
        b.settings = s;
        Ok(Action::Changed)
    }
    pub fn live_paste(&self) -> bool {
        matches!(self.mode, Mode::List | Mode::Appearance)
    }
    pub fn key(&mut self, b: &mut Backend, k: KeyEvent, busy: bool) -> Action {
        if busy && self.mode != Mode::Appearance {
            let browse = matches!(
                k.code,
                K::Esc
                    | K::Up
                    | K::Down
                    | K::PageUp
                    | K::PageDown
                    | K::Tab
                    | K::BackTab
                    | K::Home
                    | K::End
            );
            let inspect = self.mode == Mode::List
                && (matches!(k.code, K::Char('/' | 'e' | 't'))
                    || self.filter.is_some() && matches!(k.code, K::Char(_) | K::Backspace));
            let switch = self.mode == Mode::List && !self.setup() && k.code == K::Enter;
            if !browse && !inspect && !switch {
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
    fn handle(&mut self, b: &mut Backend, k: KeyEvent) -> Result<Action> {
        let ctrl = k.modifiers.contains(M::CONTROL);
        let key = k.code;
        if self.mode == Mode::Delete {
            if key == K::Char('y') {
                return self.save(b);
            }
            self.mode = Mode::List;
            return Ok(Action::Stay);
        }
        if self.setup() {
            match key {
                K::Esc => return Ok(Action::Close),
                K::Up | K::BackTab => self.selected = self.selected.saturating_sub(1),
                K::Down | K::Tab => self.selected = (self.selected + 1).min(ACCOUNTS.len()),
                K::Home => self.selected = 0,
                K::End => self.selected = ACCOUNTS.len(),
                K::Enter if self.selected < ACCOUNTS.len() => {
                    return Ok(Action::Launch(ACCOUNTS[self.selected].2.into()));
                }
                K::Enter | K::Char('a') => self.edit(b, true),
                K::Char('t') => *self = Self::appearance(b),
                _ => {}
            }
            return Ok(Action::Stay);
        }
        if self.mode == Mode::List {
            if self.filter.is_some() {
                match key {
                    K::Esc => {
                        self.filter = None;
                        self.search();
                        return Ok(Action::Stay);
                    }
                    K::Char(c) => {
                        self.filter.as_mut().unwrap().push(c);
                        self.search();
                        return Ok(Action::Stay);
                    }
                    K::Backspace => {
                        self.filter.as_mut().unwrap().pop();
                        self.search();
                        return Ok(Action::Stay);
                    }
                    _ => {}
                }
            }
            if self.items.is_empty() {
                return Ok(Action::Stay);
            }
            match key {
                K::Esc => return Ok(Action::Close),
                K::Char('/') => self.filter = Some(String::new()),
                K::Enter => return self.save(b),
                K::Char('a') => self.edit(b, true),
                K::Char('e') => self.edit(b, false),
                K::Char('t') => *self = Self::appearance(b),
                K::Char('d') => self.mode = Mode::Delete,
                K::Char('r') => {
                    let name = self
                        .items
                        .get(self.selected)
                        .context("Select an account model")?;
                    let target = b.settings.models.get(name).unwrap_or(name);
                    let provider = target.split(':').next().unwrap();
                    ensure!(
                        matches!(provider, "chatgpt" | "copilot" | "antigravity"),
                        "Select a connected account model"
                    );
                    return Ok(Action::Launch(format!("/refresh {provider}")));
                }
                K::Home => self.selected = 0,
                K::End => self.selected = self.items.len().saturating_sub(1),
                K::Up | K::PageUp => {
                    self.selected = self
                        .selected
                        .saturating_sub(if key == K::Up { 1 } else { 8 })
                }
                K::Down | K::PageDown => {
                    self.selected = (self.selected + if key == K::Down { 1 } else { 8 })
                        .min(self.items.len().saturating_sub(1))
                }
                _ => {}
            }
            return Ok(Action::Stay);
        }
        let i = self.field;
        match key {
            K::Esc if self.mode == Mode::Model => *self = Self::models(b),
            K::Esc => return Ok(Action::Close),
            K::Enter | K::Char('s') if key == K::Enter || ctrl => return self.save(b),
            K::Tab | K::Down | K::BackTab | K::Up => {
                let fields = self.fields();
                let count = fields.len();
                let at = fields.iter().position(|&idx| idx == i).unwrap_or_default();
                self.field = fields[(at
                    + if matches!(key, K::Tab | K::Down) {
                        1
                    } else {
                        count - 1
                    })
                    % count];
                if self.mode == Mode::Model && self.field == 3 {
                    self.levels = b
                        .store
                        .efforts(&format!("{}:{}", self.values[0], self.values[1]))
                }
                self.end()
            }
            K::Left | K::Right if !self.options().is_empty() => {
                let opts = self.options();
                let n = opts.len();
                let at = opts.iter().position(|v| *v == self.values[i]).unwrap_or(0);
                self.values[i] = opts[(at + if key == K::Right { 1 } else { n - 1 }) % n].into();
                self.end();
            }
            _ if self.fixed() => {}
            K::Home => self.cursor = 0,
            K::End => self.end(),
            K::Char('u') if ctrl => {
                self.values[i].clear();
                self.cursor = 0;
            }
            K::Char(c) if !ctrl => {
                self.values[i].insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            K::Left | K::Backspace if self.cursor > 0 => {
                let prev = self.values[i].floor_char_boundary(self.cursor - 1);
                if key == K::Backspace {
                    self.values[i].drain(prev..self.cursor);
                }
                self.cursor = prev;
            }
            K::Right if self.cursor < self.values[i].len() => {
                self.cursor = self.values[i].ceil_char_boundary(self.cursor + 1)
            }
            K::Delete if self.cursor < self.values[i].len() => {
                self.values[i].remove(self.cursor);
            }
            _ => {}
        }
        Ok(Action::Stay)
    }
    fn setup(&self) -> bool {
        self.mode == Mode::List && self.all.is_empty()
    }

    // Keep the four actions visible even at the minimum terminal size.
    fn render_setup(&self, f: &mut Frame, c: Color, busy: bool) {
        let area = center_rows(dialog_bounds(f.area(), 56), 11);
        let (x, y, w) = (area.x, area.y, area.width);
        let room = w - 2;
        draw(f, x + 1, y, room, "No models configured", c);
        let spacious = area.height >= 10;
        if spacious {
            draw(
                f,
                x + 1,
                y + 1,
                room,
                shortcuts(
                    room,
                    &[
                        "Sign in to discover models, or add one manually.",
                        "Sign in or add a model.",
                        "Choose a provider.",
                    ],
                ),
                SUB,
            );
        }
        let first = y + if spacious { 3 } else { 1 };
        for i in 0..=ACCOUNTS.len() {
            let row = first + i as u16;
            let active = self.selected == i;
            if active {
                f.render_widget(Block::default().bg(SURFACE), Rect::new(x, row, w, 1));
                draw(f, x, row, 1, "▎", c);
            }
            let (label, hint) = match ACCOUNTS.get(i) {
                Some(("antigravity", _, _)) => ("Google Antigravity", "Unofficial"),
                Some((_, name, _)) => (*name, "Sign in"),
                None => ("Add a model", "Ollama or API key"),
            };
            draw(f, x + 2, row, w - 2, label, if active { c } else { FG });
            if w >= 41 {
                draw(
                    f,
                    area.right() - hint.width() as u16 - 2,
                    row,
                    hint.width() as u16,
                    hint,
                    SUB,
                );
            }
        }
        if w < 41 && area.height >= 8 {
            let detail = match ACCOUNTS.get(self.selected) {
                Some(("antigravity", _, _)) => "Unofficial login",
                None => "Ollama or API key",
                _ => "Browser sign-in",
            };
            draw(f, x + 1, area.bottom() - 3, room, detail, SUB);
        }
        if busy {
            crate::view::running_hint(f, x + 1, area.bottom() - 1, room, false);
            return;
        }
        draw(
            f,
            x + 1,
            area.bottom() - 1,
            room,
            shortcuts(
                room,
                &[
                    "↑↓ choose   Enter open   a add model   Esc back",
                    "↑↓ choose   ↵ open   a add   Esc",
                    "↵ open  a add  Esc",
                ],
            ),
            c,
        );
    }

    pub fn render(&self, f: &mut Frame, b: &Backend, busy: bool) {
        let c = accent(&b.settings);
        if self.setup() {
            self.render_setup(f, c, busy);
            return;
        }
        let list = matches!(self.mode, Mode::List | Mode::Delete);
        let title = match self.mode {
            Mode::List | Mode::Delete => "Models",
            Mode::Form(s) => s.title(),
            Mode::Appearance => "Appearance",
            Mode::Model if busy => "Model details",
            Mode::Model if self.original.is_some() => "Edit model",
            _ => "Add model",
        };
        let fields = self.fields();
        let total = if list { self.items.len() } else { fields.len() };
        let current = if list {
            self.selected
        } else {
            fields
                .iter()
                .position(|&idx| idx == self.field)
                .unwrap_or_default()
        };
        let bounds = dialog_bounds(f.area(), if list { 76 } else { 68 });
        let hint_rows = if bounds.width < 64 && bounds.height >= 12 {
            2
        } else {
            1
        };
        let area = center_rows(bounds, total.max(1) + 5 + hint_rows);
        let (x, top, w) = (area.x, area.y, area.width);
        let cap = area.height as usize - 5 - hint_rows;
        let start = (current + 1).saturating_sub(cap);
        draw(
            f,
            x + 1,
            top,
            w - 2,
            &format!("{title}    {} / {total}", (current + 1).min(total)),
            c,
        );
        let hint = if list {
            self.filter
                .as_ref()
                .map(|q| format!("Search   {q}▏"))
                .unwrap_or_else(|| {
                    if b.has_model() {
                        format!("●  {}     / filter     t appearance", b.model)
                    } else {
                        "Choose a model to start    / filter".into()
                    }
                })
        } else if let Mode::Form(s) = self.mode {
            s.hint(self.field).into()
        } else if self.mode == Mode::Appearance && LOOK_FIELDS[self.field] == "Thinking" {
            "Theme or #RRGGBB. Clear to follow the muted accent.".into()
        } else if self.mode == Mode::Appearance {
            "Color name or #RRGGBB. Logo accepts face, off or /path/to.png.".into()
        } else {
            if self.mode == Mode::Model && self.field >= 11 {
                "USD per million tokens · blank for unknown · 0 for free".into()
            } else {
                "Leave optional fields blank to use provider defaults.".into()
            }
        };
        dialog_hint(
            f,
            Rect::new(x + 1, top + 1, w - 2, hint_rows as u16),
            &hint,
            SUB,
        );
        let first_row = top + 2 + hint_rows as u16;
        if total == 0 {
            draw(f, x + 2, first_row, w - 3, "No matches", SUB);
        }
        let label_width = if w >= 60 { 22 } else { (w / 2).min(20) };
        for (row, i) in (start..total).take(cap).enumerate() {
            let y = first_row + row as u16;
            let active = i == current;
            if active {
                f.render_widget(Block::default().bg(SURFACE), Rect::new(x, y, w, 1));
                draw(f, x, y, 1, "▎", c)
            }
            if list {
                let name = &self.items[i];
                let active_model = name == &b.model;
                let effort = b
                    .settings
                    .effort
                    .get(name)
                    .map(String::as_str)
                    .unwrap_or("auto");
                draw(f, x + 2, y, 2, if active_model { "●" } else { " " }, GOOD);
                let end = if w >= 48 { w - 10 } else { w };
                draw(f, x + 4, y, end - 4, name, if active { c } else { FG });
                if w >= 48 {
                    draw(f, x + end, y, 10, effort, SUB)
                }
            } else {
                let i = fields[i];
                let labels = if let Mode::Form(s) = self.mode {
                    s.labels()
                } else if self.mode == Mode::Model {
                    MODEL_FIELDS
                } else {
                    LOOK_FIELDS
                };
                draw(
                    f,
                    x + 2,
                    y,
                    label_width - 2,
                    labels[i],
                    if active { c } else { SUB },
                );
                let val = &self.values[i];
                let max = (w - label_width - 1) as usize;
                let mut first = 0;
                if active {
                    while val[first..self.cursor].width() >= max {
                        first = val.ceil_char_boundary(first + 1)
                    }
                }
                let display = if self.mode == Mode::Form(Section::Servers)
                    && i == 5
                    && (!active || busy)
                    && val != "{}"
                {
                    "••••••"
                } else if self.mode == Mode::Form(Section::Agent) && i == 4 && val.is_empty() {
                    "Follow chat model"
                } else if val.is_empty() && !active {
                    "—"
                } else {
                    &val[first..]
                };
                let tone = if self.mode == Mode::Appearance && i != 2 && i != 3 {
                    color(val).unwrap_or(c)
                } else {
                    FG
                };
                draw(f, x + label_width, y, w - label_width, display, tone);
                if active && !self.fixed() && (!busy || self.mode == Mode::Appearance) {
                    f.set_cursor_position((
                        x + label_width + val[first..self.cursor].width() as u16,
                        y,
                    ))
                }
            }
        }
        let actions: &[&str] = match self.mode {
            Mode::Delete => &[
                "Delete local settings?  y confirm    Esc cancel",
                "y delete  Esc cancel",
            ],
            Mode::List => &[
                "Enter use   a add   e edit   d delete   r refresh   Esc close",
                "↵ use  a add  e edit  / filter  Esc",
                "↵ use  a  e  /  Esc",
            ],
            _ => &[
                "Enter save   ↑↓ field   ←→ edit   Ctrl U clear   Esc back",
                "↵ save  ↑↓ field  ←→ edit  Esc back",
                "↵ save  ↑↓  ←→  Esc",
            ],
        };
        let choices = if self.mode == Mode::Form(Section::Agent) && self.field == 4 {
            let selected = &self.values[4];
            if selected.is_empty() {
                "Default · follows the active model".into()
            } else {
                b.settings.models.get(selected).unwrap_or(selected).clone()
            }
        } else if list {
            self.items
                .get(current)
                .and_then(|k| b.settings.models.get(k))
                .cloned()
                .unwrap_or_default()
        } else {
            let options = self.options();
            let spaced = options.join("   ");
            if spaced.width() <= (w - 2) as usize {
                spaced
            } else {
                options.join(" ")
            }
        };
        draw(
            f,
            x + 1,
            area.bottom() - 2,
            w - 2,
            if self.error.is_empty() {
                &choices
            } else {
                &self.error
            },
            if self.error.is_empty() { SUB } else { RED },
        );
        if busy && self.mode == Mode::List {
            draw(
                f,
                x + 1,
                area.bottom() - 1,
                w - 2,
                shortcuts(
                    w - 2,
                    &[
                        "Enter  Switch next request    e  Inspect    /  Filter    Esc  Back",
                        "Enter switch next request   e inspect   Esc back",
                        "Enter next model   Esc back",
                        "↵ next   Esc",
                    ],
                ),
                c,
            );
            return;
        }
        if busy && self.mode != Mode::Appearance {
            crate::view::running_hint(f, x + 1, area.bottom() - 1, w - 2, list);
            return;
        }
        draw(
            f,
            x + 1,
            area.bottom() - 1,
            w - 2,
            shortcuts(w - 2, actions),
            c,
        );
    }
}
