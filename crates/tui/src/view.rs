use crate::app::App;
use ratatui::{
    prelude::*,
    widgets::{Block, Clear, Paragraph},
};
use std::sync::OnceLock;
use unicode_width::UnicodeWidthStr;

const BG: Color = Color::Rgb(14, 15, 19);
const SURFACE: Color = Color::Rgb(26, 28, 35);
const FG: Color = Color::Rgb(233, 233, 239);
const SUB: Color = Color::Rgb(154, 159, 176);
const LINE: Color = Color::Rgb(60, 63, 76);
const RED: Color = Color::Rgb(255, 91, 79);
const GOOD: Color = Color::Rgb(116, 214, 176);

fn draw(f: &mut Frame, x: u16, y: u16, width: u16, text: &str, c: Color) {
    if width > 0 && y < f.area().height {
        f.render_widget(Paragraph::new(text).fg(c), Rect::new(x, y, width, 1))
    }
}
fn center(f: &mut Frame, r: Rect, y: u16, text: &str, c: Color) {
    f.render_widget(
        Paragraph::new(text).centered().fg(c).bold(),
        Rect::new(r.x, y, r.width, 1),
    )
}
fn fit(s: &str, width: u16) -> String {
    let mut len = 0;
    let mut out = String::new();
    for c in s.chars() {
        let n = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if len + n > width as usize {
            break;
        }
        len += n;
        out.push(c)
    }
    out
}
fn mask() -> &'static image::RgbImage {
    static SOURCE: OnceLock<image::RgbImage> = OnceLock::new();
    SOURCE.get_or_init(|| {
        image::load_from_memory(include_bytes!("../assets/face.png"))
            .unwrap()
            .into_rgb8()
    })
}
// Sample the supplied silhouette with 4x supersampling. The two eye slits
// ignite from the center before the jaw assembles below them.
fn face(f: &mut Frame, r: Rect, time: f32) {
    let src = mask();
    let h = r.height;
    let w = r.width;

    for row in 0..h {
        for col in 0..w {
            let mut coverage = [0u8; 2];
            let mut light = 0f32;
            for dy in 0..8 {
                for dx in 0..4 {
                    let u = ((4 * col + dx) as f32 + 0.5) / (4 * w) as f32;
                    let v = ((8 * row + dy) as f32 + 0.5) / (8 * h) as f32;
                    let x = (236. + u * 256.) as u32;
                    let y = (49. + v * 251.) as u32;
                    if src.get_pixel(x, y)[0] < 64 {
                        continue;
                    }
                    let dist = (u - 0.5).abs() * 2.;
                    let eye = v < 0.67 - 0.50 * dist;
                    let onset = if eye {
                        0.06 + dist * 0.38
                    } else {
                        0.32 + 0.56 * v
                    };
                    let phase = time - onset;
                    if phase < 0. {
                        continue;
                    }
                    light = light.max((1. - phase / 0.29).max(0.) * (1. - phase / 0.29).max(0.));
                    coverage[dy as usize / 4] += 1;
                }
            }
            if coverage == [0, 0] {
                continue;
            }
            let base = if row < h / 2 { 238. } else { 204. };
            let color = |n: u8| {
                let amount = (n as f32 / 16.).powf(0.68);
                let mix = |a: f32, b: f32| (a + (b.min(255.) - a) * amount) as u8;
                Color::Rgb(
                    mix(14., base + light * 52.),
                    mix(15., 26. + light * 162.),
                    mix(19., 24. + light * 119.),
                )
            };
            let cell = &mut f.buffer_mut()[(r.x + col, r.y + row)];
            if std::env::var_os("NO_COLOR").is_some() {
                cell.set_char(match (coverage[0] >= 5, coverage[1] >= 5) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => ' ',
                });
            } else {
                cell.set_char('▀')
                    .set_fg(color(coverage[0]))
                    .set_bg(color(coverage[1]));
            }
        }
    }
}
fn welcome(f: &mut Frame, a: &App, r: Rect, accent: Color) {
    let h = if r.height < 11 {
        r.height.saturating_sub(2)
    } else {
        r.height.saturating_sub(5)
    }
    .min(16)
    .min(r.width / 3);
    let top = r.y + r.height.saturating_sub(h + 4) / 2;
    let time = if a.intro {
        a.started.elapsed().as_secs_f32()
    } else {
        3.
    };
    if h >= 4 {
        face(f, Rect::new(r.x + r.width / 2 - h, top, 2 * h, h), time)
    }
    let y = top + h + 1;
    if y < r.bottom() {
        center(
            f,
            r,
            y,
            a.b.settings.banner.as_deref().unwrap_or("U L T R O N"),
            if time < 0.48 { LINE } else { FG },
        );
    }
    if y + 2 < r.bottom() {
        center(
            f,
            r,
            y + 2,
            if r.width > 48 {
                "/model   choose a model     /help   shortcuts"
            } else {
                "/model    /help"
            },
            if time < 0.64 { LINE } else { accent },
        )
    }
}

fn rows(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    let mut x = 0;
    for c in text.chars() {
        let n = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if c == '\n' || x + n > width {
            lines.push(std::mem::take(&mut line));
            x = 0
        }
        if c != '\n' {
            line.push(c);
            x += n
        }
    }
    lines.push(line);
    lines
}
fn chat(f: &mut Frame, a: &App, r: Rect, accent: Color) {
    let mut lines = Vec::new();
    let height = r.height as usize;
    for (name, text) in a.log.iter().rev() {
        let result = name.starts_with('↳');
        let tool = name.starts_with('›');
        let mut group = vec![];
        if result && !text.starts_with("Error") {
            if matches!(
                &name[4..],
                "edit_file" | "write_file" | "append_file" | "todo_write" | "todo_update"
            ) {
                for line in text.lines().take(10) {
                    group.push(Line::from(fit(line, r.width)).fg(diff_color(line)))
                }
            } else {
                continue;
            }
        } else if tool {
            group.push(Line::from(vec![
                Span::styled(format!("  {name}  "), accent),
                Span::styled(text.as_str(), SUB),
            ]))
        } else {
            group.push(
                Line::from(name.as_str())
                    .fg(if name == "You" { accent } else { FG })
                    .bold(),
            );
            let mut code = false;
            for line in text.split('\n') {
                if line.starts_with("~~~") || line.starts_with("\u{60}\u{60}\u{60}") {
                    code = !code;
                    continue;
                }
                let color = if result {
                    RED
                } else if code {
                    GOOD
                } else if line.starts_with('#') {
                    accent
                } else if name == "You" {
                    SUB
                } else {
                    FG
                };
                for piece in textwrap::wrap(line, r.width as usize) {
                    group.push(Line::from(piece.into_owned()).fg(color))
                }
            }
            group.push(Line::default());
        }
        lines.push(group);
        if lines.iter().map(Vec::len).sum::<usize>() > height + a.scroll {
            break;
        }
    }
    let all: Vec<_> = lines.into_iter().rev().flatten().collect();
    let skip = all.len().saturating_sub(height + a.scroll);
    f.render_widget(
        Paragraph::new(all.into_iter().skip(skip).collect::<Vec<_>>()),
        r,
    );
}
fn diff_color(s: &str) -> Color {
    if s.starts_with('+') {
        GOOD
    } else if s.starts_with('-') {
        RED
    } else {
        SUB
    }
}
pub fn render(f: &mut Frame, a: &App) {
    let full = f.area();
    let w = full.width;
    let h = full.height;
    let accent = match a.b.settings.theme.as_str() {
        "glacier" => Color::Rgb(117, 184, 248),
        "moss" => GOOD,
        _ => RED,
    };
    f.render_widget(Block::default().bg(BG).fg(FG), full);
    if w < 22 || h < 7 {
        draw(f, 0, 0, w, "Resize for Ultron", accent);
        return;
    }
    let margin = if w >= 88 { 4 } else { 1 };
    let width = (w - margin * 2).min(112);
    let x = (w - width) / 2;
    let path =
        a.b.store
            .root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
    let left = if !a.branch.is_empty() && width >= 60 {
        format!("◆  {path}   ⎇ {}", a.branch)
    } else {
        format!("◆  {path}")
    };
    let model = fit(&a.b.model, width / 2);
    let mw = model.width() as u16;
    draw(f, x, 1, width - mw - 1, &left, FG);
    draw(f, x + width - mw, 1, mw, &model, accent);

    let available = (width - 6) as usize;
    let input = rows(&a.input, available);
    let mut pre = rows(&a.input[..a.cursor], available);
    if pre.last().unwrap().width() == available {
        pre.push(String::new())
    }
    let max_rows = if a.expanded {
        h - 6
    } else {
        (h / 3).clamp(1, 6)
    };
    let num = if a.expanded {
        max_rows
    } else {
        input.len().max(pre.len()).min(max_rows as usize) as u16
    };
    let skip = pre.len().saturating_sub(num as usize);
    let y = h - num - 3;
    let box_area = Rect::new(x, y - 1, width, num + 2);
    f.render_widget(Block::default().bg(SURFACE), box_area);
    let active = if a.question.is_some() {
        Color::Yellow
    } else {
        accent
    };
    for i in y - 1..=y + num {
        draw(f, x, i, 1, "▎", active)
    }
    draw(f, x + 2, y, 1, "❯", active);
    for (i, line) in input.iter().skip(skip).take(num as usize).enumerate() {
        draw(f, x + 4, y + i as u16, width - 5, line, FG)
    }
    if a.input.is_empty() {
        let hint = if let Some((_, approval, _)) = &a.question {
            if *approval {
                "Approve?  y / N  ·  Enter to confirm"
            } else {
                "Your answer…"
            }
        } else if a.png.is_some() {
            "Image attached · add a prompt…"
        } else if a.task.is_some() {
            "Working…"
        } else {
            "Ask Ultron to build, fix, or explain…"
        };
        draw(f, x + 5, y, width - 6, hint, SUB);
    }
    let mut body = Rect::new(x + 1, 3, width - 2, (y - 1).saturating_sub(4));
    if body.height > 0 {
        if a.log.is_empty() {
            let mut hero = body;
            hero.height = hero.height.saturating_sub(a.choices.len().min(7) as u16);
            welcome(f, a, hero, accent)
        } else {
            chat(f, a, body, accent)
        }
    }
    if !a.choices.is_empty() {
        let count = a.choices.len().min(7).min(body.height as usize);
        let skip = (a.selected + 1).saturating_sub(count);
        for (row, (i, (cmd, desc))) in a
            .choices
            .iter()
            .enumerate()
            .skip(skip)
            .take(count)
            .enumerate()
        {
            let rect = Rect::new(x, y - 1 - count as u16 + row as u16, width, 1);
            f.render_widget(Clear, rect);
            f.render_widget(
                Block::default().bg(if i == a.selected {
                    Color::Rgb(49, 51, 63)
                } else {
                    SURFACE
                }),
                rect,
            );
            let c = if i == a.selected { accent } else { FG };
            let text = if cmd.starts_with("/import ") && cmd.len() > width as usize {
                desc
            } else {
                cmd
            };
            draw(f, x + 2, rect.y, width - 3, text, c);
            if width > 54 && cmd.len() < 23 {
                draw(f, x + 26, rect.y, width - 27, desc, SUB)
            }
        }
    }
    if let Some((prompt, _, _)) = &a.question {
        body.y = 2;
        body.height = y.saturating_sub(3);
        f.render_widget(Clear, body);
        let lines = rows(prompt, body.width as usize);
        let start = a
            .scroll
            .min(lines.len().saturating_sub(body.height as usize));
        f.render_widget(
            Paragraph::new(lines[start..].join("\n"))
                .bg(BG)
                .fg(Color::Yellow),
            body,
        );
    }
    let footer = if a.question.is_some() {
        "PgUp/Dn review    Esc decline".into()
    } else if !a.choices.is_empty() {
        "↑ ↓ navigate    Tab complete    ↵ choose".into()
    } else if a.task.is_some() {
        let pulse = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let mark = if a.motion {
            pulse[(a.elapsed.elapsed().as_millis() / 80 % 10) as usize]
        } else {
            "●"
        };
        format!(
            "{mark}  {}  {}s    ^C interrupt",
            if a.loop_goal.is_some() {
                "Loop"
            } else {
                "Working"
            },
            a.elapsed.elapsed().as_secs()
        )
    } else if a.expanded {
        "F5 close composer    Ctrl Enter send".into()
    } else if a.scroll > 0 {
        "PgDn  return to latest".into()
    } else if a.png.is_some() {
        "◈  PNG attached".into()
    } else if width >= 58 {
        "↵ send    / commands    F5 compose".into()
    } else {
        "↵ send   / commands".into()
    };
    draw(f, x + 1, h - 1, width - 2, &footer, SUB);
    let status = if a.b.yolo {
        "YOLO".into()
    } else if a.tokens > 0 {
        format!("{} tokens", a.tokens)
    } else {
        "ask before shell".into()
    };
    let sw = status.width() as u16;
    if width > sw + footer.width() as u16 + 3 {
        draw(
            f,
            x + width - sw - 1,
            h - 1,
            sw,
            &status,
            if a.b.yolo { accent } else { SUB },
        )
    }
    if let Some((title, text)) = &a.panel {
        let area = Rect::new(x, 1, width, h - 2);
        f.render_widget(Clear, area);
        f.render_widget(Block::default().bg(SURFACE), area);
        draw(f, x + 2, 2, width - 4, title, accent);
        let lines = rows(text, (width - 4) as usize);
        let start = a.scroll.min(lines.len().saturating_sub((h - 6) as usize));
        for (i, s) in lines.iter().skip(start).take((h - 6) as usize).enumerate() {
            draw(f, x + 2, 4 + i as u16, width - 4, s, diff_color(s))
        }
        draw(f, x + 2, h - 2, width - 4, "↑ ↓ scroll   Esc close", FG);
    } else {
        f.set_cursor_position((
            x + 4 + pre.last().unwrap().width() as u16,
            y + (pre.len() - skip - 1) as u16,
        ));
    }
}
