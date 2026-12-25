//! A short, noninteractive view of the current session's plan.
use super::*;
use ultron_core::Todo;

pub(super) fn dock(
    f: &mut Frame,
    area: Rect,
    items: &[Todo],
    accent: Color,
    p: &Palette,
    progress: Option<f32>,
) -> u16 {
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
    if focus.is_none() {
        title.push_span(Span::styled("  Complete", p.sub));
    }
    let hint = if expanded { "  /todos" } else { "" };
    if (expanded || focus.is_none()) && title.width() + 12 + hint.width() <= area.width as usize {
        // A fractional cell makes even single-step advances legible.
        let filled = progress.unwrap_or(done as f32 / count as f32) * 10.0;
        title.push_span("  ");
        for i in 0..10 {
            let amount = (filled - i as f32).clamp(0.0, 1.0);
            title.push_span(Span::styled("━", blend(LINE, accent, amount)));
        }
        title.push_span(Span::styled(hint, p.sub));
    }
    let Some(index) = focus else {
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
    f.render_widget(title, Rect::new(area.x, y, area.width, 1));
    let start = index.saturating_sub(1).min(count - cap);
    for (i, task) in items[start..start + cap].iter().enumerate() {
        let rect = Rect::new(area.x, y + 1 + i as u16, area.width, 1);
        f.render_widget(label(task, rect.width.saturating_sub(3)), rect);
    }
    height
}
