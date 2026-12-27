//! The expanded editor and Markdown preview share a draft and a single tab bar.
use super::*;
use crate::app::Composer;

const TABS: [(u16, &str); 2] = [(2, " Write "), (10, " Preview ")];
const TAB_ROW: u16 = 2;

pub(crate) fn tab_at((row, col): (u16, u16)) -> Option<bool> {
    TABS.iter()
        .position(|(x, label)| row == TAB_ROW && (*x..*x + label.width() as u16).contains(&col))
        .map(|index| index == 1)
}

pub(super) fn render(f: &mut Frame, a: &mut App, accent: Color, p: &Palette) {
    let (w, h) = (f.area().width, f.area().height);
    let preview = a.composer.preview();
    let top = if h >= 10 { 4 } else { 3 };
    let height = h - top - 3;
    let width = w - 6;
    let cap = height as usize;

    f.render_widget(
        Block::default().bg(p.panel),
        Rect::new(0, TAB_ROW, w, h - 4),
    );
    for (i, (x, label)) in TABS.iter().enumerate() {
        let style = if (i == 1) == preview {
            Style::new()
                .fg(accent)
                .bg(blend(p.panel, accent, 0.13))
                .bold()
        } else {
            Style::new().fg(p.sub)
        };
        f.render_widget(
            Span::styled(*label, style),
            Rect::new(*x, TAB_ROW, label.width() as u16, 1),
        );
    }
    for y in TAB_ROW..h - 2 {
        draw(f, 0, y, 1, "▎", accent);
    }

    let mut status = if a.png.is_some() {
        "PNG attached".to_owned()
    } else if a.task.is_some() {
        "Working…".into()
    } else {
        let count = a.input.split_whitespace().count();
        format!("{count} word{}", if count == 1 { "" } else { "s" })
    };
    if let Composer::Preview { offset, page } = &mut a.composer {
        let lines = markdown(a.input.trim(), width, accent, p.fg);
        *page = cap.saturating_sub(1).max(1);
        *offset = (*offset).min(lines.len().saturating_sub(cap));
        if lines.len() > cap {
            status = format!("{}–{} / {}", *offset + 1, *offset + cap, lines.len());
        }
        if a.input.trim().is_empty() {
            draw(f, 3, top, width, "Nothing to preview yet.", p.sub);
        }
        for (i, line) in lines.iter().skip(*offset).take(cap).enumerate() {
            a.copy[top as usize + i] = Some(lines.copy_row(*offset + i, 3, width));
            f.render_widget(line, Rect::new(3, top + i as u16, width, 1));
        }
    } else {
        let input = rows(&a.input, width as usize);
        let pre = rows(&a.input[..a.cursor], width as usize);
        let column = pre.last().unwrap().width() as u16;
        let row = pre.len() - 1 + usize::from(column == width);
        let skip = (row + 1).saturating_sub(cap);
        for (i, line) in input.iter().skip(skip).take(cap).enumerate() {
            draw(f, 3, top + i as u16, width, line, p.fg);
        }
        copy::draft(
            &mut a.copy,
            &a.input,
            &input,
            skip,
            Rect::new(3, top, width, height),
        );
        if a.input.is_empty() {
            draw(f, 4, top, width - 1, "Write a message in Markdown…", p.sub);
        }
        f.set_cursor_position((3 + column % width, top + (row - skip) as u16));
    }
    if status.width() + 23 <= w as usize {
        f.render_widget(
            Line::from(status).fg(p.sub).right_aligned(),
            Rect::new(21, TAB_ROW, w - 23, 1),
        );
    }

    let hints: &[&str] = if preview {
        &[
            "Tab edit    ↑↓ scroll    Ctrl+Enter or Ctrl+J send    F5 collapse",
            "Tab edit   ↑↓ scroll   Ctrl+J send   F5 close",
            "Tab edit   ↑↓ scroll   Ctrl+J send",
            "Tab edit  ^J send",
        ]
    } else if let Some((cmd, _)) = a.choices.get(a.selected) {
        draw(f, 3, h - 3, width, cmd, accent);
        &[
            "↑↓ select    Tab complete    Shift Tab preview",
            "Tab complete   ⇧Tab preview",
            "Tab use  ⇧Tab view",
        ]
    } else {
        &[
            "Tab preview    Enter newline    Ctrl+Enter or Ctrl+J send    F5 collapse",
            "Tab preview   Ctrl+Enter or Ctrl+J send   F5 close",
            "Tab preview   Ctrl+J send   F5 close",
            "Tab preview  ^J send",
            "Tab view  ^J send",
        ]
    };
    let meter = context_meter(a.context, if w >= 90 { 23 } else { 12 }, accent, p.sub);
    let mw = meter.width() as u16;
    let help = shortcuts(w - 2, hints);
    draw(f, 1, h - 1, w - 2, help, p.sub);
    if a.b.has_model() && help.width() + mw as usize + 4 <= w as usize {
        f.render_widget(meter, Rect::new(w - mw - 1, h - 1, mw, 1));
    }
}
