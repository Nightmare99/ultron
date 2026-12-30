//! Full, scrollable activity. Reverse exchanges, never their component lines.
use super::*;
use std::hash::BuildHasher;

#[derive(Default)]
pub(crate) struct View {
    pub oldest_first: bool,
    pub page: usize,
    entries: Vec<Option<(u64, Formatted)>>,
}

fn tools(
    name: &str,
    args: Option<&str>,
    result: Option<&str>,
    width: u16,
    accent: Color,
    p: &Palette,
) -> Formatted {
    let inner = width - 3;
    let mut lines = Formatted::default();
    let label = match name {
        "load_skill" => "Skill",
        "load_agent" => "Agent",
        other => other,
    };
    lines.wrap(
        Line::from(vec![
            Span::styled("›  ", accent),
            Span::styled(label, accent).bold(),
        ]),
        width as usize,
    );
    if let Some(args) = args {
        let mut command = Formatted::default();
        for line in bash::clean(args).lines() {
            command.wrap(Line::from(line).fg(p.fg), inner as usize);
        }
        command.omit_gutter(3);
        for row in &mut command.lines {
            row.spans.insert(0, Span::raw("   "));
        }
        lines.extend(command);
    }
    if let Some(result) = result {
        let mut report = Formatted::default();
        let failed = result.starts_with("Error:")
            || result
                .lines()
                .next()
                .and_then(|s| s.strip_prefix("exit "))
                .and_then(|s| s.parse::<i32>().ok())
                .is_some_and(|code| code != 0);
        if matches!(name, "load_skill" | "load_agent")
            && !failed
            && let Some((origin, body)) = result.split_once('\n')
        {
            report.wrap(Line::from(origin).fg(p.sub), inner as usize);
            report.extend(markdown(body, inner, accent, p.fg));
        } else if result.trim().is_empty() {
            report.wrap(
                Line::from(result_text(name, result)).fg(p.sub),
                inner as usize,
            );
        } else {
            for (i, mut row) in bash::terminal_lines(result).into_iter().enumerate() {
                let fg = if failed && i == 0 { p.red } else { p.sub };
                row.style = Style::default().fg(fg).patch(row.style);
                report.wrap(row, inner as usize);
            }
        }
        report.omit_gutter(3);
        let rail = if failed { blend(p.red, BG, 0.55) } else { LINE };
        for row in &mut report.lines {
            row.spans.insert(0, Span::styled("│  ", rail));
        }
        lines.extend(report);
    }
    lines.push(Line::default());
    lines
}

pub(super) fn render(f: &mut Frame, a: &mut App, accent: Color, p: &Palette) {
    let area = content_bounds(f.area());
    let width = area.width;
    let gap = if area.height >= 15 { 2 } else { 1 };
    let y = area.y + gap;
    let height = (area.height - 2 * gap) as usize;
    let view = &mut a.activity;
    view.page = height;
    let order = match (view.oldest_first, width >= 23) {
        (false, true) => "Newest first",
        (true, true) => "Oldest first",
        (false, false) => "Newest",
        (true, false) => "Oldest",
    };
    let room = width.saturating_sub(11 + order.width() as u16);
    let header = Line::from(vec![
        Span::styled("Activity", accent).bold(),
        Span::styled(format!("  {}", elide(&a.title, room)), p.sub),
    ]);
    f.render_widget(header, Rect::new(area.x, area.y, width, 1));
    let label_width = order.width() as u16;
    draw(
        f,
        area.right() - label_width,
        area.y,
        label_width,
        order,
        p.sub,
    );
    let keys = shortcuts(
        width,
        &[
            "↑↓ Scroll    PgUp PgDn Page    Home End Jump    Tab Reverse order    F12 Shell    Esc Back",
            "↑↓ Scroll   Home End Jump   Tab Reverse   F12 Shell   Esc Back",
            "↑↓ Scroll   Tab Reverse   Esc Back",
            "↑↓  Tab Order  Esc",
        ],
    );
    draw(f, area.x, area.bottom() - 1, width, keys, p.sub);
    if a.log.is_empty() {
        center(f, area, area.y + area.height / 2, "No activity yet", p.sub);
        return;
    }
    // Pair only adjacent matches. A cancelled tool or an unrelated notice
    // must never consume the entry next to it.
    let mut groups = vec![];
    let mut i = 0;
    while i < a.log.len() {
        let paired = a.log[i].0.strip_prefix("› ").is_some_and(|name| {
            a.log
                .get(i + 1)
                .and_then(|(role, _)| role.strip_prefix("↳ "))
                == Some(name)
        });
        groups.push((i, paired));
        i += if paired { 2 } else { 1 };
    }
    if !view.oldest_first {
        groups.reverse();
    }
    // Only format groups through the visible page. Reuse complete reports
    // during scrolling and when the agent is still sending new deltas.
    view.entries.resize_with(a.log.len(), || None);
    let mut total = 0usize;
    let mut laid_out = Vec::new();
    for (index, paired) in groups {
        let (role, body) = &a.log[index];
        let result = paired.then(|| a.log[index + 1].1.as_str());
        let file = a.updates.get(&index);
        let key =
            std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default()
                .hash_one((role, body, result, file, width, accent, p));
        let slot = &mut view.entries[index];
        if slot.as_ref().is_none_or(|(old, _)| *old != key) {
            let lines = if let Some(update) = file {
                file_lines(update, width, accent, p, true)
            } else if let Some(name) = role.strip_prefix("› ") {
                tools(name, Some(body), result, width, accent, p)
            } else if let Some(name) = role.strip_prefix("↳ ") {
                tools(name, None, Some(body), width, accent, p)
            } else if role == "Thinking" {
                thinking(body, width, accent, p, true)
            } else {
                format_entry(role, body, width, accent, p)
            };
            *slot = Some((key, lines));
        }
        laid_out.push((index, total));
        total += slot.as_ref().unwrap().1.len();
        if total >= a.scroll.saturating_add(height) {
            break;
        }
    }
    a.scroll = a.scroll.min(total.saturating_sub(height));
    for (index, start) in laid_out {
        let lines = &view.entries[index].as_ref().unwrap().1;
        for (i, line) in lines
            .iter()
            .enumerate()
            .skip(a.scroll.saturating_sub(start))
        {
            let row = start + i - a.scroll;
            if row >= height {
                return;
            }
            let row = y + row as u16;
            a.copy[row as usize] = Some(lines.copy_row(i, area.x, width));
            f.render_widget(line, Rect::new(area.x, row, width, 1));
        }
    }
}
