//! A bounded extension of the composer. Keep the chat viewport above it.
use super::*;
use crate::app::Question;

pub(super) fn dock(
    f: &mut Frame,
    copy: &mut [Option<CopyRow>],
    q: &mut Question,
    bottom: u16,
    tone: Color,
    p: &Palette,
    phase: Option<f32>,
) -> u16 {
    let width = f.area().width;
    let available = bottom.saturating_sub(6).max(2).min(bottom);
    let limit = (f.area().height.saturating_mul(2) / 5)
        .clamp(2, 12)
        .min(available);
    let heading = usize::from(limit >= 4);
    let fixed = q.choices.as_ref().is_some_and(|c| !c.allow_other);
    let padding = usize::from(limit >= 8);
    let bottom_padding = if fixed { padding } else { 0 };
    let budget = limit as usize - heading - padding - bottom_padding;
    let mut prompt = Formatted::default();
    // Keep approval text literal: in particular, don't treat shell syntax as Markdown.
    for line in q.prompt.trim_end().split('\n') {
        prompt.wrap(
            Line::from(line.replace('\t', "    ")).fg(p.fg),
            (width - 6) as usize,
        );
    }
    let mut options = Formatted::default();
    let mut selected = 0..0;
    if let Some(choices) = &q.choices {
        for (i, label) in choices.options.iter().enumerate() {
            let active = i == q.selected;
            let start = options.len();
            let mut wrapped = Formatted::default();
            let check = if !choices.multi_select {
                ""
            } else if q.checked.contains(&i) {
                "[×] "
            } else {
                "[ ] "
            };
            let indent = 2 + check.width();
            wrapped.wrap(Line::from(label.as_str()), (width - 5) as usize - indent);
            wrapped.omit_gutter(indent as u16);
            for (n, row) in wrapped.lines.iter_mut().enumerate() {
                let prefix = if n == 0 {
                    format!("{}{}", if active { "› " } else { "  " }, check)
                } else {
                    " ".repeat(indent)
                };
                row.spans.insert(
                    0,
                    Span::styled(
                        prefix,
                        if active || q.checked.contains(&i) {
                            tone
                        } else {
                            p.sub
                        },
                    ),
                );
                row.style = if active {
                    Style::new().fg(tone).bg(blend(p.panel, p.fg, 0.09)).bold()
                } else {
                    Style::new().fg(p.fg)
                };
            }
            options.extend(wrapped);
            if active {
                selected = start..options.len();
            }
        }
    }
    let min_prompt = prompt.len().min((budget / 2).clamp(1, 3));
    let choice_rows = options.len().min(budget.saturating_sub(min_prompt)).min(5);
    let prompt_rows = prompt.len().min(budget - choice_rows);
    let gap = usize::from(padding > 0 && choice_rows > 0 && budget > choice_rows + prompt_rows);
    let count = heading + prompt_rows + gap + choice_rows + padding + bottom_padding;
    let top = bottom - count as u16;
    let title_y = top + padding as u16;
    f.render_widget(
        Block::default().bg(p.panel),
        Rect::new(0, top, width, bottom - top),
    );
    for y in top..bottom {
        let color = phase.map_or(tone, |t| feedback::rail(tone, (y - top) as usize, count, t));
        draw(f, 0, y, 1, "▎", color);
    }
    let prompt_max = prompt.len() - prompt_rows;
    // Page through the prompt first, then through a selection longer than
    // the available rows. Changing selection keeps the prompt position.
    let overflow = selected.len().saturating_sub(choice_rows);
    q.offset = q.offset.min(prompt_max + overflow);
    let prompt_start = q.offset.min(prompt_max);
    q.page = if overflow > 0 {
        prompt_rows.min(choice_rows).max(1)
    } else {
        prompt_rows.max(1)
    };
    let choice_start = if selected.is_empty() {
        options.len().saturating_sub(choice_rows)
    } else if overflow > 0 {
        selected.start + q.offset.saturating_sub(prompt_max)
    } else {
        selected.end.saturating_sub(choice_rows).min(selected.start)
    };
    if heading > 0 {
        let title = if q.approval { "Permission" } else { "Question" };
        f.render_widget(
            Line::from(title).fg(tone).bold(),
            Rect::new(3, title_y, width - 4, 1),
        );
        let detail = if prompt_max + overflow > 0 {
            if width < 38 {
                "PgUp/Dn".into()
            } else {
                format!("PgUp/Dn   {} / {}", q.offset + 1, prompt_max + overflow + 1)
            }
        } else if let Some(c) = &q.choices {
            if q.selected == c.options.len() {
                "Custom answer".into()
            } else if c.multi_select {
                format!("{} selected", q.checked.len())
            } else {
                format!("{} / {}", q.selected + 1, c.options.len())
            }
        } else {
            String::new()
        };
        let space = width.saturating_sub(title.len() as u16 + 8);
        if detail.width() <= space as usize {
            f.render_widget(
                Line::from(detail).fg(p.sub).right_aligned(),
                Rect::new(width - space - 3, title_y, space, 1),
            );
        }
    }
    let y = title_y + heading as u16;
    for (i, row) in prompt
        .iter()
        .skip(prompt_start)
        .take(prompt_rows)
        .enumerate()
    {
        copy[y as usize + i] = Some(prompt.copy_row(prompt_start + i, 3, width - 5));
        f.render_widget(row, Rect::new(3, y + i as u16, width - 5, 1));
    }
    let y = y + (prompt_rows + gap) as u16;
    for (i, row) in options
        .iter()
        .skip(choice_start)
        .take(choice_rows)
        .enumerate()
    {
        copy[y as usize + i] = Some(options.copy_row(choice_start + i, 2, width - 4));
        f.render_widget(row, Rect::new(2, y + i as u16, width - 4, 1));
    }
    top
}

pub(super) fn footer(q: &Question, width: u16) -> String {
    let mut hints = Vec::new();
    if let Some(c) = &q.choices {
        hints.push("↑↓ move");
        if c.multi_select {
            hints.push("Space toggle");
        }
        hints.push(if q.approval {
            "↵ confirm"
        } else {
            "↵ choose"
        });
        if c.allow_cancel {
            hints.push("Esc cancel");
        }
    } else {
        hints.push(if q.approval {
            "y / N  ↵ confirm"
        } else {
            "↵ reply"
        });
        hints.push(if q.approval {
            "Esc decline"
        } else {
            "Esc cancel"
        });
    }
    if width < 36 {
        if let Some(c) = &q.choices {
            if c.multi_select {
                return "↑↓  Space  ↵ submit".into();
            }
            return if c.allow_cancel {
                "↑↓  ↵ pick  Esc back"
            } else {
                "↑↓  ↵ choose"
            }
            .into();
        }
        if q.approval {
            return "y / N  ↵ confirm".into();
        }
    }
    if width < 55 {
        hints.join("  ")
    } else {
        hints.join("    ")
    }
}
