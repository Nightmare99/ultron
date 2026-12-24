//! A short, noninteractive view of the current session's plan.
use super::*;
use ultron_core::Todo;

pub(super) fn dock(f: &mut Frame, area: Rect, items: &[Todo], accent: Color, p: &Palette) -> u16 {
    let count = items.len();
    if count == 0 || area.height == 0 {
        return 0;
    }
    let done = items.iter().filter(|t| t.status == "completed").count();
    let focus = items
        .iter()
        .position(|t| t.status == "in_progress")
        .or_else(|| items.iter().position(|t| t.status == "pending"));
    let cap = count.min(3);
    let expanded = focus.is_some() && area.height as usize >= cap + 2;
    let height = if expanded { cap as u16 + 2 } else { 1 };
    let y = area.bottom() - height;
    let mut title = Line::from(vec![
        Span::styled("TODOs  ", p.sub),
        Span::styled(format!("{done}/{count}"), accent).bold(),
    ]);
    let Some(index) = focus else {
        title.push_span(Span::styled("  Complete", p.sub));
        f.render_widget(title, Rect::new(area.x, y, area.width, 1));
        return height;
    };
    let label = |task: &Todo, width| {
        let (mark, tone, text) = match task.status.as_str() {
            "completed" => ("✓", p.sub, &task.content),
            "in_progress" => (
                "›",
                accent,
                task.active_form
                    .as_ref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&task.content),
            ),
            _ => ("○", p.sub, &task.content),
        };
        let text = text.replace(['\t', '\r', '\n'], " ");
        Line::from(vec![
            Span::styled(format!("{mark}  "), tone),
            Span::styled(
                elide(&text, width),
                if task.status == "in_progress" {
                    p.fg
                } else {
                    p.sub
                },
            ),
        ])
    };
    if !expanded {
        title.push_span("  ");
        let room = area.width.saturating_sub(title.width() as u16 + 3);
        title.spans.extend(label(&items[index], room).spans);
        f.render_widget(title, Rect::new(area.x, y, area.width, 1));
        return height;
    }
    if area.width >= 34 {
        let filled = done * 10 / count;
        title.push_span(Span::styled(format!("  {}", "━".repeat(filled)), accent));
        title.push_span(Span::styled("━".repeat(10 - filled), LINE));
        title.push_span(Span::styled("  /todos", p.sub));
    }
    f.render_widget(title, Rect::new(area.x, y, area.width, 1));
    let start = index.saturating_sub(1).min(count - cap);
    for (i, task) in items[start..start + cap].iter().enumerate() {
        let rect = Rect::new(area.x, y + 1 + i as u16, area.width, 1);
        f.render_widget(label(task, rect.width.saturating_sub(3)), rect);
    }
    height
}
