//! Search and inspect local definitions without starting a model request.
use crate::view::{self, FG, SUB, SURFACE, accent, draw};
use crossterm::event::KeyCode as K;
use ratatui::{prelude::*, widgets::Block};
use ultron_core::{Backend, Entry};

pub struct Library {
    agents: bool,
    entries: Vec<(String, Entry)>,
    query: String,
    matches: Vec<usize>,
    selected: usize,
    preview: bool,
    offset: usize,
}
pub enum Action {
    Stay,
    Close,
    Use(String),
}

impl Library {
    pub fn new(b: &Backend, agents: bool, query: &str) -> Self {
        let entries = b
            .store
            .catalog(if agents { "agents" } else { "skills" })
            .into_iter()
            .collect();
        let mut library = Self {
            agents,
            entries,
            query: query.into(),
            matches: vec![],
            selected: 0,
            preview: false,
            offset: 0,
        };
        library.filter();
        library
    }
    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.matches = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, (name, e))| {
                let text = format!("{name} {} {}", e.source, e.description()).to_lowercase();
                query
                    .split_whitespace()
                    .all(|s| text.contains(s))
                    .then_some(i)
            })
            .collect();
        self.matches.sort_by_key(|&i| {
            let name = self.entries[i].0.to_lowercase();
            (
                name != query,
                !name.starts_with(&query),
                name.contains(':'),
                self.entries[i].1.source != "Built in",
            )
        });
        self.selected = 0;
        self.offset = 0;
        self.preview = false;
    }
    pub fn paste(&mut self, s: &str) {
        self.query.extend(s.chars().filter(|c| !c.is_control()));
        self.filter()
    }
    fn entry(&self) -> Option<&(String, Entry)> {
        self.matches.get(self.selected).map(|&i| &self.entries[i])
    }
    pub fn key(&mut self, b: &Backend, k: K) -> Action {
        let last = self.matches.len().saturating_sub(1);
        match k {
            K::Esc | K::Left if self.preview => self.preview = false,
            K::Esc => return Action::Close,
            K::Tab | K::BackTab => *self = Self::new(b, !self.agents, ""),
            K::Right if self.entry().is_some() => self.preview = true,
            K::Enter => {
                if let Some((name, _)) = self.entry() {
                    let prefix = if self.agents { "/agent " } else { "$" };
                    return Action::Use(format!("{prefix}{name} "));
                }
            }
            K::Up | K::PageUp if self.preview => {
                self.offset = self.offset.saturating_sub(if k == K::Up { 1 } else { 8 })
            }
            K::Down | K::PageDown if self.preview => {
                self.offset = self.offset.saturating_add(if k == K::Down { 1 } else { 8 })
            }
            K::Home => self.selected = 0,
            K::End => self.selected = last,
            K::Up | K::PageUp => {
                self.selected = self.selected.saturating_sub(if k == K::Up { 1 } else { 8 })
            }
            K::Down | K::PageDown => {
                self.selected = (self.selected + if k == K::Down { 1 } else { 8 }).min(last)
            }
            K::Backspace => {
                self.query.pop();
                self.filter()
            }
            K::Char(c) => self.paste(&c.to_string()),
            _ => {}
        }
        if !self.preview {
            self.offset = 0;
        }
        Action::Stay
    }
    pub fn render(&mut self, f: &mut Frame, b: &Backend) {
        let bounds = view::dialog_bounds(f.area(), if self.preview { 88 } else { 112 });
        let w = bounds.width;
        let c = accent(&b.settings);
        let full = f.area().width < 78 || self.preview;
        let split = if full { w } else { (w / 3).clamp(28, 44) };
        let preview_x = if full { 2 } else { split + 3 };
        let width = w - preview_x - 2;
        let lines = if (!full || self.preview)
            && let Some((name, entry)) = self.entry()
        {
            let mut lines = vec![
                Line::from(name.clone()).fg(c).bold(),
                Line::from(entry.source).fg(SUB),
            ];
            let mut details = format!("{}\n\n{}", entry.path.display(), entry.description());
            if self.agents {
                let tools = entry.meta["tools"]
                    .as_array()
                    .map(|v| {
                        if v.is_empty() {
                            "none".into()
                        } else {
                            v.iter()
                                .filter_map(|t| t.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    })
                    .unwrap_or_else(|| "default".into());
                details += &format!(
                    "\n\nModel   {}\nTools   {tools}",
                    entry.meta["model"].as_str().unwrap_or(if b.has_model() {
                        &b.model
                    } else {
                        "inherit"
                    })
                );
            }
            for (i, s) in details.lines().enumerate() {
                view::wrap(
                    Line::from(s).fg(if i == 0 { SUB } else { FG }),
                    width as usize,
                    &mut lines,
                );
            }
            lines.push(Line::default());
            let opts = tui_markdown::Options::new(view::Markdown(c)).table_width(width);
            for line in tui_markdown::from_str_with_options(&entry.text, &opts).lines {
                view::wrap(line, width as usize, &mut lines)
            }
            lines
        } else {
            vec![]
        };
        // Keep the list in place when moving between entries with different
        // descriptions. Opening a preview gives it all the space it needs.
        let rows = if self.preview {
            lines.len()
        } else if !full && !lines.is_empty() {
            self.matches.len().max(16)
        } else {
            self.matches.len().max(1)
        };
        let area = view::center_rows(bounds, rows + 6);
        let (x, top) = (area.x, area.y);
        let (label, other) = if self.agents {
            ("Agents", "Skills")
        } else {
            ("Skills", "Agents")
        };
        let heading = format!("{label}   {} / {}", self.matches.len(), self.entries.len());
        draw(f, x + 2, top, w - 3, &heading, c);
        if w >= 46 {
            draw(f, x + w - 16, top, 15, &format!("Tab   {other}"), SUB);
        }
        let search = if self.query.is_empty() {
            "Type to filter".into()
        } else {
            format!("{}▏", self.query)
        };
        draw(
            f,
            x + 2,
            top + 2,
            w - 4,
            &search,
            if self.query.is_empty() { SUB } else { FG },
        );
        let cap = (area.height - 6) as usize;
        let start = (self.selected + 1).saturating_sub(cap);
        if self.entry().is_none() {
            draw(f, x + 2, top + 4, w - 3, "No matches", SUB);
        } else if !self.preview {
            for (row, (index, &i)) in self
                .matches
                .iter()
                .enumerate()
                .skip(start)
                .take(cap)
                .enumerate()
            {
                let (name, entry) = &self.entries[i];
                let y = top + 4 + row as u16;
                let active = index == self.selected;
                if active {
                    f.render_widget(Block::default().bg(SURFACE), Rect::new(x, y, split, 1));
                    draw(f, x, y, 1, "▎", c);
                }
                let end = if full && w >= 49 { w - 21 } else { split };
                draw(f, x + 2, y, end - 3, name, if active { c } else { FG });
                if end < split {
                    draw(f, x + end, y, 20, entry.source, SUB);
                }
            }
        }
        self.offset = self.offset.min(lines.len().saturating_sub(cap));
        for (i, line) in lines.iter().skip(self.offset).take(cap).enumerate() {
            f.render_widget(line, Rect::new(x + preview_x, top + 4 + i as u16, width, 1))
        }
        let help: &[&str] = if self.preview {
            &["↑ ↓ scroll   Enter use   Esc back", "↑↓  ↵ use  Esc back"]
        } else {
            &[
                "Enter use   → preview   ↑ ↓ browse   Tab switch   Esc close",
                "Enter use   → view   Tab switch   Esc close",
                "↵ use  → view  Tab swap  Esc back",
                "↵ use  →  Tab  Esc",
            ]
        };
        draw(
            f,
            x + 2,
            area.bottom() - 1,
            w - 3,
            view::shortcuts(w - 3, help),
            c,
        );
    }
}
