pub(crate) mod bash;
mod copy;
use copy::Formatted;
pub(crate) use copy::{CopyRow, selection, wrap};
pub(super) mod composer;
mod feedback;
pub(crate) use feedback::Feedback;
mod question;
pub(crate) mod quota;
pub(crate) mod tasks;
mod todos;
mod typing;
pub(crate) mod usage;
use crate::app::App;
use ratatui::{
    prelude::*,
    widgets::{Block, Clear, Paragraph},
};
use std::sync::OnceLock;
pub(crate) use typing::Typing;
use unicode_width::UnicodeWidthStr;

pub const BG: Color = Color::Rgb(0, 0, 0);
pub const SURFACE: Color = Color::Rgb(21, 21, 21);
pub const FG: Color = Color::Rgb(232, 242, 245);
pub const SUB: Color = Color::Rgb(144, 165, 173);
const LINE: Color = Color::Rgb(63, 63, 63);
pub const RED: Color = Color::Rgb(255, 128, 123);
pub const GOOD: Color = Color::Rgb(116, 214, 176);
const CYAN: Color = Color::Rgb(66, 230, 245);
pub fn color(name: &str) -> Option<Color> {
    Some(match name {
        "cyan" => CYAN,
        "glacier" => Color::Rgb(117, 184, 248),
        "moss" => GOOD,
        "ember" => Color::Rgb(255, 91, 79),
        "violet" => Color::Rgb(191, 160, 255),
        "amber" => Color::Rgb(255, 192, 78),
        _ => {
            let hex = name.strip_prefix('#')?;
            if hex.len() != 6 {
                return None;
            }
            let n = u32::from_str_radix(hex, 16).ok()?;
            Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
        }
    })
}
pub fn accent(s: &ultron_core::Settings) -> Color {
    color(&s.theme).unwrap_or(CYAN)
}
#[derive(Hash)]
struct Palette {
    fg: Color,
    sub: Color,
    panel: Color,
    notification: Color,
    thinking: Option<Color>,
    good: Color,
    red: Color,
}
impl Palette {
    fn new(s: &ultron_core::Settings) -> Self {
        let get =
            |k: &str, fallback: Color| s.palette.get(k).and_then(|v| color(v)).unwrap_or(fallback);
        Self {
            fg: get("text", FG),
            sub: get("secondary", SUB),
            thinking: s.palette.get("thinking").and_then(|v| color(v)),
            panel: get("panel", SURFACE),
            notification: get("notification", Color::Rgb(32, 32, 32)),
            good: get("added", GOOD),
            red: get("removed", RED),
        }
    }
}
pub fn load_logo(path: &str) -> anyhow::Result<image::GrayImage> {
    let path = std::path::Path::new(path);
    anyhow::ensure!(
        path.is_absolute() && path.is_file(),
        "Use an absolute PNG file path"
    );
    let img = image::ImageReader::open(path)?
        .decode()?
        .thumbnail(600, 600)
        .to_rgba8();
    let transparent = img.pixels().any(|p| p[3] < 128);
    Ok(image::GrayImage::from_fn(
        img.width(),
        img.height(),
        |x, y| {
            let p = img.get_pixel(x, y);
            image::Luma([if transparent {
                p[3]
            } else {
                p[0].max(p[1]).max(p[2])
            }])
        },
    ))
}

pub fn draw(f: &mut Frame, x: u16, y: u16, width: u16, text: &str, c: Color) {
    if width > 0 && y < f.area().height {
        f.render_widget(Paragraph::new(text).fg(c), Rect::new(x, y, width, 1))
    }
}

// Align the header and footer with the transcript. Keep the last row
// available for controls in short terminals.
fn content_bounds(screen: Rect) -> Rect {
    screen.inner(Margin {
        horizontal: if screen.width < 50 { 1 } else { 2 },
        vertical: u16::from(screen.height >= 24),
    })
}

/// Keep screen-sized views away from the edges when there is room. Measure
/// wrapped content at this width before centering the actual number of rows.
pub(super) fn dialog_bounds(screen: Rect, max_width: u16) -> Rect {
    let margin = Margin {
        horizontal: match screen.width {
            0..32 => 0,
            32..48 => 1,
            _ => 2,
        },
        vertical: if screen.height >= 24 { 1 } else { 0 },
    };
    let inner = screen.inner(margin);
    inner.centered_horizontally(Constraint::Length(max_width.min(inner.width)))
}

pub(super) fn center_rows(bounds: Rect, rows: usize) -> Rect {
    let height = rows.min(bounds.height as usize) as u16;
    bounds.centered_vertically(Constraint::Length(height))
}

/// Use the most descriptive set of shortcuts that fits without clipping a key.
pub(super) fn shortcuts<'a>(width: u16, variants: &[&'a str]) -> &'a str {
    variants
        .iter()
        .copied()
        .find(|s| s.width() <= width as usize)
        .unwrap_or("Esc")
}

pub(super) fn running_hint(f: &mut Frame, x: u16, y: u16, width: u16, inspect: bool) {
    let full = if inspect {
        "Running · read only    / filter    e inspect    Esc back"
    } else {
        "Running · read only    ↑↓ browse    Esc back"
    };
    draw(
        f,
        x,
        y,
        width,
        shortcuts(
            width,
            &[
                full,
                "Running · read only   Esc back",
                "Running · read only",
                "Read only · Esc",
                "Read only",
            ],
        ),
        Color::Rgb(235, 188, 101),
    );
}

pub(super) fn dialog_hint(f: &mut Frame, area: Rect, text: &str, color: Color) {
    f.render_widget(
        Paragraph::new(text)
            .fg(color)
            .wrap(ratatui::widgets::Wrap { trim: true }),
        area,
    );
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
fn elide(text: &str, width: u16) -> String {
    if text.width() <= width as usize {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut short = fit(text, width - 1);
    short.push('…');
    short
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
fn face(f: &mut Frame, r: Rect, time: f32, tone: Color, custom: Option<&image::GrayImage>) {
    let Color::Rgb(red, green, blue) = tone else {
        return;
    };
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
                    let alpha = if let Some(img) = custom {
                        let ratio = img.width() as f32 / img.height() as f32;
                        let xx = (u - 0.5) * (1. / ratio).max(1.) + 0.5;
                        let yy = (v - 0.5) * ratio.max(1.) + 0.5;
                        if !(0.0..1.0).contains(&xx) || !(0.0..1.0).contains(&yy) {
                            continue;
                        }
                        img.get_pixel(
                            (xx * img.width() as f32) as u32,
                            (yy * img.height() as f32) as u32,
                        )[0]
                    } else {
                        src.get_pixel(x, y)[0]
                    };
                    if alpha < 64 {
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
            let color = |n: u8| {
                let coverage = (n as f32 / 16.).powf(0.68);
                let channel = |c: u8| {
                    let base = c as f32 * (1. - 0.28 * row as f32 / h as f32);
                    ((base + (255. - base) * light) * coverage) as u8
                };
                Color::Rgb(channel(red), channel(green), channel(blue))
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
    let h = if a.b.settings.logo == "off" {
        0
    } else if r.height < 11 {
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
        face(
            f,
            Rect::new(r.x + r.width / 2 - h, top, 2 * h, h),
            time,
            color(&a.b.settings.logo_color).unwrap_or(accent),
            a.logo.as_ref(),
        )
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
            if !a.b.has_model() {
                shortcuts(
                    r.width,
                    &["F7   Models     /help   Shortcuts", "F7   Models"],
                )
            } else if r.width > 48 {
                "/model   choose a model     /help   shortcuts"
            } else {
                "/model    /help"
            },
            if time < 0.64 { LINE } else { accent },
        )
    }
}

// Cursor offsets are bytes into the original draft. Looking only at the prefix
// would put the caret on the wrong row when the rest of a word wraps.
fn draft_rows(text: &str, cursor: usize, width: usize) -> (Vec<&str>, usize, u16) {
    use unicode_segmentation::UnicodeSegmentation;
    let mut lines = vec![];
    let mut caret = (0, 0);
    let mut offset = 0;
    for logical in text.split('\n') {
        let mut start = 0;
        let mut last_space = 0;
        let mut cells = 0;
        let mut push = |start: usize, end: usize| {
            if (offset + start..=offset + end).contains(&cursor) {
                caret = (lines.len(), text[offset + start..cursor].width() as u16);
            }
            lines.push(&logical[start..end]);
        };
        for (i, cluster) in logical.grapheme_indices(true) {
            let n = cluster.width();
            let space = cluster.trim().is_empty();
            if cells + n > width && i > start {
                let mut cut = if !space && last_space > start {
                    last_space
                } else {
                    i
                };
                // An unbroken token longer than a row must split. Never
                // separate the code points of a single visible character.
                if logical[cut..i].width() + n > width {
                    cut = i;
                }
                push(start, cut);
                start = cut;
                cells = logical[start..i].width();
            }
            cells += n;
            if space {
                last_space = i + cluster.len();
            }
        }
        push(start, logical.len());
        offset += logical.len() + 1;
    }
    if caret.1 as usize >= width {
        caret = (caret.0 + 1, 0);
    }
    (lines, caret.0, caret.1)
}
#[derive(Clone)]
pub(super) struct Markdown(pub(super) Color);
impl tui_markdown::StyleSheet for Markdown {
    fn heading(&self, _: u8) -> Style {
        Style::default().fg(self.0).bold()
    }
    fn heading_marker(&self, _: u8) -> &str {
        ""
    }
    fn code_block_fence(&self) -> &str {
        ""
    }
    fn code(&self) -> Style {
        Style::default().fg(self.0).bg(SURFACE)
    }
    fn link(&self) -> Style {
        Style::default().fg(self.0).underlined()
    }
    fn blockquote(&self) -> Style {
        Style::default().fg(SUB).italic()
    }
}

fn blend(base: Color, ink: Color, amount: f32) -> Color {
    let (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) = (base, ink) else {
        return ink;
    };
    let ch = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount) as u8;
    Color::Rgb(ch(r, x), ch(g, y), ch(b, z))
}

pub(super) fn result_text(tool: &str, raw: &str) -> String {
    let mut text = raw.replace('\t', "    ");
    text.retain(|ch| !ch.is_control() || ch == '\n');
    if text.trim().is_empty() {
        return match tool {
            "grep_search" | "glob_search" => "No matches",
            "list_directory" => "Empty directory",
            "read_file" => "No text in the selected range",
            "outline_file" => "No declarations found",
            "subagent_status" => "No specialist tasks",
            _ => "Completed without output",
        }
        .into();
    }
    text
}

fn markdown(text: &str, width: u16, accent: Color, fg: Color) -> Formatted {
    let clean = text.replace('\t', "    ");
    let options = tui_markdown::Options::new(Markdown(accent)).table_width(width);
    let mut lines = Formatted::default();
    use tui_markdown::pulldown_cmark::{Event, Options, Parser};
    // Keep the renderer's Markdown extensions while retaining source line
    // breaks in the terminal. Only the layout engine adds soft wraps.
    let flags = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_GFM
        | Options::ENABLE_TABLES;
    let events = Parser::new_ext(&clean, flags).map(|event| match event {
        Event::SoftBreak => Event::HardBreak,
        other => other,
    });
    for mut line in options.render_events(events).lines {
        line.style = Style::default().fg(fg).patch(line.style);
        lines.wrap(line, width as usize);
    }
    lines
}

fn thinking_style(accent: Color, p: &Palette) -> Style {
    Style::default()
        .fg(p.thinking.unwrap_or_else(|| blend(p.sub, accent, 0.45)))
        .italic()
}

fn format_entry(name: &str, text: &str, width: u16, accent: Color, p: &Palette) -> Formatted {
    let mut lines = Formatted::default();
    if matches!(name, "› load_skill" | "› load_agent") {
        let label = if name == "› load_skill" {
            "› Skill  "
        } else {
            "› Agent  "
        };
        lines.wrap(
            Line::from(vec![
                Span::styled(label, accent),
                Span::styled(text.replace('\n', " "), p.fg).bold(),
            ]),
            width as usize,
        );
        return lines;
    }
    if name == "› execute_shell" {
        let label = if width < 31 {
            "$ "
        } else {
            "› execute_shell  "
        };
        let command = result_text("execute_shell", text).replace('\n', " ↵ ");
        lines.push(Line::from(vec![
            Span::styled(label, accent),
            Span::styled(
                elide(&command, width.saturating_sub(label.width() as u16)),
                p.fg,
            ),
        ]));
        return lines;
    }
    if name == "↳ execute_shell" {
        let clean = result_text("execute_shell", text);
        let mut rows = clean.lines().filter(|s| !s.trim().is_empty()).peekable();
        while lines.len() < 3 {
            let Some(row) = rows.next() else { break };
            let failed = row
                .strip_prefix("exit ")
                .and_then(|s| s.parse::<i32>().ok())
                .is_some_and(|code| code != 0);
            let tone = if lines.is_empty() && (failed || row.starts_with("Error:")) {
                p.red
            } else {
                p.sub
            };
            let hint = if lines.len() == 2 && rows.peek().is_some() {
                "  … F3"
            } else {
                ""
            };
            let room = width.saturating_sub(2 + hint.width() as u16);
            lines.push(Line::from(vec![
                Span::styled(format!("  {}", elide(row, room)), tone),
                Span::styled(hint, accent),
            ]));
        }
        lines.push(Line::default());
        return lines;
    }
    if name == "Thinking" {
        let style = thinking_style(accent, p);
        let ink = style.fg.unwrap_or(p.sub);
        let rail = blend(ink, BG, 0.20);
        let border = Style::default().fg(blend(p.panel, rail, 0.55)).not_bold();
        let inner = width.saturating_sub(3).max(1);
        // Keep the opening stable while new deltas arrive. F3 reads the
        // original log, so even a single huge line only needs a short prefix.
        const ROWS: usize = 5;
        let text = text.trim();
        let end = text.floor_char_boundary(text.len().min(4096));
        let clean = text[..end].replace('\t', "    ");
        let options = tui_markdown::Options::new(Markdown(rail)).table_width(inner);
        for row in clean.lines() {
            if lines.len() > ROWS {
                break;
            }
            if row.trim().is_empty() {
                lines.push(Line::default());
                continue;
            }
            for line in tui_markdown::from_str_with_options(row, &options).lines {
                lines.wrap(line, inner as usize);
            }
        }
        let mut header = Line::from(vec![
            Span::styled("╭  ", border),
            Span::styled("Thinking", ink).bold(),
        ]);
        if lines.len() > ROWS || end < text.len() {
            use unicode_segmentation::UnicodeSegmentation;
            let hint = if width >= 30 {
                "   ·   F3 full text"
            } else {
                " · F3"
            };
            header.push_span(Span::styled(hint, p.sub));
            lines.truncate(ROWS);
            if let Some(last) = lines.lines.last_mut() {
                // Leave one cell for the ellipsis without dropping styling.
                while last.width() >= inner as usize {
                    let span = last.spans.last_mut().unwrap();
                    let content = span.content.to_mut();
                    if let Some((i, _)) = content.grapheme_indices(true).next_back() {
                        content.truncate(i);
                    }
                    if content.is_empty() {
                        last.spans.pop();
                    }
                }
                last.push_span("…");
            }
        }
        for line in &mut lines.lines {
            for span in &mut line.spans {
                span.style = span.style.patch(style);
                span.style.bg = None;
            }
            line.spans.insert(0, Span::styled("│  ", border));
        }
        lines.header(header);
        lines.omit_gutter(3);
        lines.push(Line::default());
        return lines;
    }
    let result = name.strip_prefix("↳ ");
    if let Some(tool) = result
        && !text.starts_with("Error")
    {
        let clean = result_text(tool, text);
        let text = clean.as_str();
        if matches!(tool, "load_skill" | "load_agent")
            && let Some((origin, body)) = text.split_once('\n')
            && let Some((source, _)) = origin.split_once(" · ")
        {
            let hint = if width >= 40 {
                "  ·  F3 instructions"
            } else {
                "  ·  F3"
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!(
                        "  {}",
                        elide(source, width.saturating_sub(2 + hint.width() as u16))
                    ),
                    p.sub,
                ),
                Span::styled(hint, accent),
            ]));
            let description = body.lines().next().unwrap_or_default();
            if !description.is_empty() {
                let room = width.saturating_sub(2).max(1);
                let mut summary = Formatted::default();
                summary.wrap(
                    Line::from(elide(description, room.saturating_mul(2))).fg(p.sub),
                    room as usize,
                );
                for line in &mut summary.lines {
                    line.spans.insert(0, Span::raw("  "));
                }
                summary.omit_gutter(2);
                lines.extend(summary);
            }
        } else if matches!(tool, "recall" | "list_memories") {
            let mut results = text.lines();
            for result in results.by_ref().take(5) {
                let body = result.splitn(3, "  ").nth(2).unwrap_or(result);
                let preview = fit(body, width.saturating_sub(4).saturating_mul(2));
                let ellipsis = if preview.len() < body.len() {
                    "…"
                } else {
                    ""
                };
                lines.wrap(
                    Line::from(format!("  {preview}{ellipsis}")).fg(p.sub),
                    width as usize,
                );
            }
            if results.next().is_some() {
                lines.push(Line::from("  … F6 memories").fg(accent));
            }
        } else if matches!(tool, "remember" | "forget" | "revise_memory") {
            lines.wrap(Line::from(format!("  {text}")).fg(p.sub), width as usize);
        } else {
            let mut truncated = false;
            let mut rows = text.lines().filter(|row| !row.trim().is_empty());
            for row in rows.by_ref().take(4) {
                let preview = fit(row, width.saturating_sub(4).saturating_mul(2));
                let clipped = preview.len() < row.len();
                truncated |= clipped;
                lines.wrap(
                    Line::from(format!("  {preview}{}", if clipped { "…" } else { "" })).fg(p.sub),
                    width as usize,
                );
            }
            if truncated || rows.next().is_some() {
                lines.push(Line::from("  … F3 activity").fg(accent));
            }
        }
        lines.push(Line::default());
        return lines;
    }
    if name.starts_with('›') {
        let memory = name == "› remember";
        let header = Line::from(vec![
            Span::styled(format!("{name}  "), accent),
            Span::styled(text.replace('\n', " "), if memory { p.fg } else { p.sub }),
        ]);
        if memory {
            lines.wrap(header, width as usize);
        } else {
            lines.push(header);
        }
        return lines;
    }
    let level = name.strip_prefix("Notification · ");
    let notice = name == "Notification" || level.is_some();
    let padded = notice || name == "You";
    let tone = match level {
        Some("Info") => CYAN,
        Some("Success") => p.good,
        Some("Warning") => Color::Rgb(235, 188, 101),
        Some("Error") => p.red,
        _ => accent,
    };
    if !notice && name != "Ultron ·" {
        lines.push(
            Line::from(name.to_owned())
                .fg(if name == "You" { accent } else { p.fg })
                .bold(),
        );
    }
    if notice || matches!(name, "You" | "Ultron" | "Ultron ·") {
        let width = if padded {
            width.saturating_sub(4).max(1)
        } else {
            width
        };
        lines.extend(markdown(
            text,
            width,
            tone,
            if name == "Ultron ·" { p.sub } else { p.fg },
        ));
    } else {
        for s in text.replace('\t', "    ").split('\n') {
            lines.wrap(
                Line::from(s).fg(if result.is_some() { p.red } else { p.sub }),
                width as usize,
            )
        }
    }
    if padded {
        let background = if name == "You" {
            p.panel
        } else if level.is_some() {
            blend(p.notification, tone, 0.065)
        } else {
            p.notification
        };
        lines.header(Line::default());
        lines.omit_gutter(2);
        lines.push(Line::default());
        for line in &mut lines.lines {
            line.style.bg = Some(background);
            line.spans.insert(
                0,
                if level.is_some() {
                    Span::styled("▎ ", tone)
                } else {
                    Span::raw("  ")
                },
            );
        }
    }
    lines.push(Line::default());
    lines
}

fn file_lines(
    change: &ultron_core::FileUpdate,
    width: u16,
    accent: Color,
    p: &Palette,
    full: bool,
) -> Formatted {
    use unicode_segmentation::UnicodeSegmentation;
    let mut rows = Formatted::default();
    let mut header = Line::from(vec![
        Span::styled(format!("  {}  ", change.action), accent).bold(),
    ]);
    let plus = format!(" +{}", change.added);
    let minus = format!("  -{}  ", change.removed);
    let used = header.width() + plus.width() + minus.width();
    let path = change.path.replace(['\n', '\r', '\t'], " ");
    if full || used + 6 > width as usize {
        header.push_span(Span::styled(plus, p.good));
        header.push_span(Span::styled(minus, p.red));
        rows.push(header.bg(p.panel));
        rows.wrap(
            Line::from(format!("  {path}")).fg(p.fg).bold(),
            width as usize,
        );
    } else {
        let size = width as usize - used;
        let mut short = path.as_str();
        if short.width() > size {
            let mut used = 1;
            for (i, g) in path.grapheme_indices(true).rev() {
                if used + g.width() > size {
                    break;
                }
                used += g.width();
                short = &path[i..];
            }
            header.push_span(Span::styled("…", p.sub));
        }
        header.push_span(Span::styled(short.to_owned(), p.fg).bold());
        header
            .push_span(" ".repeat((size + header.spans[0].width()).saturating_sub(header.width())));
        header.push_span(Span::styled(plus, p.good));
        header.push_span(Span::styled(minus, p.red));
        rows.push(header);
    }
    for row in &mut rows.lines {
        row.style.bg = Some(p.panel);
    }
    let digits = change
        .lines
        .iter()
        .map(|l| l.number)
        .max()
        .unwrap_or_default()
        .to_string()
        .len()
        .max(2);
    let room = (width as usize).saturating_sub(digits + 6).max(2);
    for line in &change.lines {
        if line.new_hunk {
            rows.push(Line::from("  ⋯").fg(p.sub));
        }
        let (ink, tint) = match line.sign {
            '+' => (p.good, Color::Rgb(7, 28, 23)),
            '-' => (p.red, Color::Rgb(35, 16, 20)),
            _ => (p.sub, BG),
        };
        let text = line.text.replace('\t', "    ");
        let mut pieces = Formatted::default();
        if full {
            pieces.wrap(Line::from(text), room);
        } else if text.width() > room {
            pieces.push(Line::from(format!("{}…", fit(&text, room as u16 - 1))));
        } else {
            pieces.push(Line::from(text));
        }
        pieces.omit_gutter((digits + 6) as u16);
        for (i, piece) in pieces.lines.iter_mut().enumerate() {
            let mut row = if i == 0 {
                Line::from(vec![
                    Span::styled(format!("  {:>digits$} ", line.number), p.sub),
                    Span::styled(format!(" {} ", line.sign), ink).bold(),
                ])
            } else {
                Line::from(" ".repeat(digits + 6))
            };
            row.spans.append(&mut piece.spans);
            *piece = row.fg(if line.sign == ' ' { p.sub } else { p.fg }).bg(tint);
        }
        rows.extend(pieces);
    }
    if change.omitted > 0 {
        let hint = if change.preview {
            ""
        } else {
            "   F4 full diff"
        };
        rows.wrap(
            Line::from(format!("  … {} more lines{hint}", change.omitted)).fg(p.sub),
            width as usize,
        );
    }
    rows.push(Line::default());
    rows
}

#[derive(Default)]
pub struct ChatCache {
    entries: Vec<(u64, Formatted)>,
    total: usize,
}
fn chat(
    f: &mut Frame,
    a: &mut App,
    r: Rect,
    accent: Color,
    p: &Palette,
    notice: Option<(usize, f32)>,
) {
    let streaming = a.streaming_active();
    use std::hash::BuildHasher;
    let cache = &mut a.cache;
    let mut total = 0;
    cache.entries.truncate(a.log.len());
    for (i, (name, text)) in a.log.iter().enumerate() {
        // A cancelled or interleaved call may never get an adjacent result.
        let standalone = name.strip_prefix("› ").is_some_and(|tool| {
            a.log
                .get(i + 1)
                .and_then(|(label, _)| label.strip_prefix("↳ "))
                != Some(tool)
        });
        let file = a.updates.get(&i);
        let key =
            std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default()
                .hash_one((name, text, r.width, accent, p, standalone, file));
        if cache.entries.get(i).is_none_or(|(old, _)| *old != key) {
            let mut lines = if let Some(c) = file {
                file_lines(c, r.width, accent, p, false)
            } else {
                format_entry(name, text, r.width, accent, p)
            };
            if standalone {
                lines.push(Line::default());
            }
            if i + 1 == a.log.len()
                && let Some(typing) = a.typing.as_mut()
            {
                typing.format(&lines);
            }
            if i == cache.entries.len() {
                cache.entries.push((key, lines));
            } else {
                cache.entries[i] = (key, lines);
            }
        }
        total += cache.entries[i].1.len();
    }
    let partial = a
        .typing
        .as_mut()
        .and_then(|typing| typing.advance(std::time::Instant::now()));
    if let Some((visible, _)) = partial
        && let Some((_, lines)) = cache.entries.last()
    {
        total = total - lines.len() + visible;
    }
    let height = r.height as usize;
    let limit = total.saturating_sub(height);
    let offset = if a.panel.is_none() && a.question.is_none() {
        if a.scroll > 0 && streaming {
            a.scroll = a.scroll.saturating_add(total.saturating_sub(cache.total))
        }
        a.scroll = a.scroll.min(limit);
        a.scroll
    } else {
        0
    };
    cache.total = total;
    let mut skip = limit - offset;
    let mut row = 0;
    for (entry, (_, lines)) in cache.entries.iter().enumerate() {
        if skip >= lines.len() {
            skip -= lines.len();
            continue;
        }
        for (index, line) in lines.iter().enumerate().skip(skip) {
            if row >= r.height {
                return;
            }
            let target = &mut a.copy[(r.y + row) as usize];
            if let Some((_, width)) = partial
                && limit - offset + row as usize + 1 == total
            {
                let width = width.min(r.width);
                *target = Some(lines.copy_row(index, r.x, width));
                f.render_widget(line, Rect::new(r.x, r.y + row, width, 1));
                if width < r.width {
                    draw(f, r.x + width, r.y + row, 1, "▏", accent);
                }
                return;
            }
            *target = Some(lines.copy_row(index, r.x, r.width));
            f.render_widget(line, Rect::new(r.x, r.y + row, r.width, 1));
            // Tint only the rendered rail. The cached Markdown and copy rows
            // remain valid for the entire notification.
            if let Some((target, phase)) = notice
                && target == entry
                && index + 1 < lines.len()
            {
                let cell = &mut f.buffer_mut()[(r.x, r.y + row)];
                cell.set_fg(feedback::rail(cell.fg, index, lines.len() - 1, phase));
            }
            row += 1
        }
        skip = 0
    }
}
fn diff_color(s: &str, p: &Palette) -> Color {
    if s.starts_with('+') {
        p.good
    } else if s.starts_with('-') {
        p.red
    } else {
        p.sub
    }
}

// A single sweep moves from left to right. Keep the label stationary
// and reserve exactly one row, regardless of the frame or segment count.
fn compact_line(
    phase: ultron_core::Compaction,
    tick: Option<u64>,
    width: u16,
    accent: Color,
) -> Line<'static> {
    use ultron_core::Compaction::*;
    let (label, current, total) = match phase {
        Summarizing { current, total } => ("Compacting context", current, total),
        Merging { current, total } => ("Merging notes", current, total),
        Finished { .. } => return Line::default(),
    };
    let label = if width < 34 { "Compacting" } else { label };
    let detail = if total > 1 {
        format!("   {current}/{total}")
    } else {
        String::new()
    };
    let len = (width as usize)
        .saturating_sub(label.len() + detail.len() + 4)
        .min(20);
    let mut spans = vec![];
    if len >= 4 {
        let head = tick.map(|t| t as usize % (len + 3));
        for index in 0..len {
            let offset = head.and_then(|n| n.checked_sub(index));
            let (glyph, light) = match offset {
                Some(0) => ("█", 1.),
                Some(1) => ("▓", 0.85),
                Some(2) => ("▒", 0.70),
                Some(3) => ("░", 0.52),
                _ if tick.is_none() && index * total.max(1) < current * len => ("━", 0.85),
                _ => ("━", 0.22),
            };
            spans.push(Span::styled(glyph, blend(BG, accent, light)));
        }
        spans.push(Span::raw("  "));
    }
    spans.push(Span::styled(label, accent).bold());
    spans.push(Span::styled(detail, SUB));
    Line::from(spans).centered()
}

fn context_meter(
    c: ultron_core::ContextUsage,
    width: u16,
    accent: Color,
    sub: Color,
) -> Line<'static> {
    let left = c.remaining_percent();
    let tone = if left <= 10 {
        RED
    } else if left <= 100 - c.compact_percent + 5 {
        Color::Rgb(235, 188, 101)
    } else {
        accent
    };
    let mut parts = vec![];
    let ring = match left {
        0 => "○",
        1..=34 => "◔",
        35..=64 => "◑",
        65..=94 => "◕",
        _ => "●",
    };
    if c.history_bytes && width < 32 {
        let label = if width >= 23 {
            "history  "
        } else if width >= 12 {
            "hist "
        } else {
            "H"
        };
        parts.push(Span::styled(label, sub));
    } else if width >= 32 {
        parts.push(Span::styled(
            if c.history_bytes {
                "history  "
            } else {
                "context  "
            },
            sub,
        ));
    }
    parts.push(Span::styled(ring, tone));
    if width >= 23 && (!c.history_bytes || width >= 32) {
        let filled = ((left as usize + 5) / 10)
            .clamp(usize::from(left > 0), if left < 100 { 9 } else { 10 });
        parts.push(Span::styled(format!(" {}", "━".repeat(filled)), tone));
        parts.push(Span::styled("━".repeat(10 - filled), LINE));
    }
    let approx = if c.estimated { "~" } else { "" };
    parts.push(Span::styled(format!(" {approx}{left:>3}%"), tone));
    if width >= 12 && (!c.history_bytes || width >= 23) {
        parts.push(Span::styled(" free", sub));
    }
    Line::from(parts)
}

pub fn render(f: &mut Frame, a: &mut App) {
    render_at(f, a, std::time::Instant::now());
}

pub(crate) fn render_at(f: &mut Frame, a: &mut App, now: std::time::Instant) {
    let full = f.area();
    let w = full.width;
    let h = full.height;
    a.copy.clear();
    a.copy.resize(h as usize, None);
    let accent = accent(&a.b.settings);
    let p = Palette::new(&a.b.settings);
    f.render_widget(Block::default().bg(BG).fg(p.fg), full);
    if w < 22 || h < 7 {
        draw(f, 0, 0, w, "Resize for Ultron", accent);
        return;
    }
    if let Some(bash) = &mut a.bash {
        bash.render(f, &a.b, accent, &p, &mut a.copy);
        return;
    }
    if let Some(tasks) = &mut a.tasks {
        tasks.render(f, accent, &p, a.motion, &mut a.copy);
        return;
    }
    if let Some(limits) = &mut a.quota {
        limits.render(f, accent, &p, a.motion);
        return;
    }
    if let Some(editor) = &a.editor {
        editor.render(f, &a.b, a.task.is_some());
        return;
    }
    if let Some(lib) = &mut a.library {
        lib.render(f, &a.b);
        return;
    }
    if let Some(p) = &a.preferences {
        p.render(f, &a.b, a.task.is_some());
        return;
    }
    if let Some((title, text)) = &a.panel {
        if title == "Usage" {
            usage::render(f, a, accent, &p);
            return;
        }
        let preferred = if a.review_update.is_some() {
            120
        } else {
            let longest = text.lines().map(UnicodeWidthStr::width).max().unwrap_or(0);
            (longest.max(title.width()) + 4).clamp(46, 104) as u16
        };
        let bounds = dialog_bounds(full, preferred);
        let inner = bounds.width - 4;
        let mut lines = Formatted::default();
        if title == "Activity" && !a.log.is_empty() {
            for (role, body) in &a.log {
                if matches!(role.as_str(), "You" | "Ultron" | "Ultron ·") {
                    lines.extend(format_entry(role, body, inner, accent, &p));
                } else if matches!(role.as_str(), "↳ load_skill" | "↳ load_agent")
                    && !body.starts_with("Error:")
                    && let Some((origin, content)) = body.split_once('\n')
                {
                    lines.wrap(Line::from(origin).fg(p.sub), inner as usize);
                    lines.extend(markdown(content, inner, accent, p.fg));
                    lines.push(Line::default());
                } else {
                    // Keep complete tool output and thinking visible in the activity log.
                    let body = body.replace('\t', "    ");
                    lines.wrap(
                        Line::from(role.as_str()).fg(diff_color(role, &p)),
                        inner as usize,
                    );
                    for line in body.lines() {
                        let style = if role == "Thinking" {
                            thinking_style(accent, &p)
                        } else {
                            Style::default().fg(diff_color(line, &p))
                        };
                        lines.wrap(Line::styled(line, style), inner as usize);
                    }
                    lines.push(Line::default());
                }
            }
        } else {
            for line in text.split('\n') {
                if title == "Logs"
                    && let Some((when, rest)) = line.split_once(' ')
                    && when.ends_with('Z')
                    && let Some((level, body)) = rest.split_once(' ')
                {
                    let ink = match level {
                        "CRITICAL" | "ERROR" => p.red,
                        "WARNING" => Color::Rgb(235, 188, 101),
                        "DEBUG" => p.sub,
                        _ => accent,
                    };
                    let (event, fields) = body.split_once(' ').unwrap_or((body, ""));
                    lines.wrap(
                        Line::from(vec![
                            Span::styled(format!("{}  ", when.replace('T', " ")), p.sub),
                            Span::styled(format!("{level}  "), ink),
                            Span::styled(event, p.fg).bold(),
                        ]),
                        inner as usize,
                    );
                    // Keep key=value pairs together at the right edge.
                    let mut row = String::new();
                    for field in fields.split_whitespace() {
                        if !row.is_empty() && row.width() + field.width() + 1 > inner as usize {
                            lines.wrap(
                                Line::from(std::mem::take(&mut row)).fg(p.sub),
                                inner as usize,
                            );
                        }
                        if !row.is_empty() {
                            row.push(' ');
                        }
                        row.push_str(field);
                    }
                    lines.wrap(Line::from(row).fg(p.sub), inner as usize);
                    lines.push(Line::default());
                } else {
                    lines.wrap(Line::from(line).fg(diff_color(line, &p)), inner as usize);
                }
            }
        }
        if let Some(c) = &a.review_update {
            lines.extend(file_lines(c, inner, accent, &p, true));
        }
        let area = center_rows(bounds, lines.len() + 6);
        let cap = (area.height - 6) as usize;
        let x = area.x + 2;
        f.render_widget(Block::default().bg(p.panel), area);
        draw(f, x, area.y + 1, inner, title, accent);
        a.scroll = a.scroll.min(lines.len().saturating_sub(cap));
        for (i, line) in lines.iter().skip(a.scroll).take(cap).enumerate() {
            a.copy[area.y as usize + 3 + i] = Some(lines.copy_row(a.scroll + i, x, inner));
            f.render_widget(line, Rect::new(x, area.y + 3 + i as u16, inner, 1));
        }
        let help = if inner < 22 {
            "↑↓ move  Esc close"
        } else {
            "↑ ↓ scroll   Esc close"
        };
        draw(f, x, area.bottom() - 2, inner, help, p.fg);
        return;
    }
    let width = w;
    let x = 0;
    let bounds = content_bounds(full);
    let h = bounds.bottom();
    let pad = bounds.x;
    let model_room = bounds.width - bounds.width / 3;
    let path =
        a.b.store
            .root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
    let left = if !a.branch.is_empty() && bounds.width >= 60 {
        format!("◆  {path}   ⎇ {}", a.branch)
    } else {
        format!("◆  {path}")
    };
    let left = if a.title.is_empty() {
        left
    } else {
        format!("{left}   ·   {}", a.title)
    };
    let model = if a.switching() {
        let running = a.running_model.as_deref().unwrap_or_default();
        if running.width() + 3 + a.b.model.width() <= model_room as usize {
            format!("{running} → {}", a.b.model)
        } else {
            format!("Next {}", elide(&a.b.model, model_room.saturating_sub(5)))
        }
    } else if !a.b.has_model() {
        if bounds.width >= 40 {
            "No model selected"
        } else {
            "No model"
        }
        .into()
    } else if let Some(e) = a.b.settings.effort.get(&a.b.model) {
        format!("{}  ·  {e}", a.b.model)
    } else {
        a.b.model.clone()
    };
    let model = elide(&model, model_room);
    let mw = model.width() as u16;
    let left_width = bounds.width - mw - 1;
    draw(f, pad, 1, left_width, &elide(&left, left_width), p.fg);
    draw(f, bounds.right() - mw, 1, mw, &model, accent);

    if a.composer.expanded() {
        composer::render(f, a, accent, &p);
        return;
    }
    if a.b.settings.check_updates
        && let Some(tag) = &a.available_release
    {
        let message = if bounds.width >= 42 {
            format!("↑  Ultron {tag} available    /updates")
        } else {
            format!("↑ {tag}  /updates")
        };
        draw(f, pad, 0, bounds.width, &message, accent);
    }
    let available = (width - 6) as usize;
    let (input, row, column) = draft_rows(&a.input, a.cursor, available);
    let max_rows = if a.question.is_some() {
        (h / 5).clamp(1, 4)
    } else {
        (h / 3).clamp(1, 6)
    };
    let num = input.len().max(row + 1).min(max_rows as usize) as u16;
    let skip = (row + 1).saturating_sub(num as usize);
    let y = h - num - 3;
    let box_area = Rect::new(x, y - 1, width, num + 2);
    let fixed = a
        .question
        .as_ref()
        .and_then(|q| q.choices.as_ref())
        .is_some_and(|c| !c.allow_other);
    let active = if a.question.as_ref().is_some_and(|q| q.approval) {
        Color::Rgb(235, 188, 101)
    } else {
        accent
    };
    let picking = a
        .question
        .as_ref()
        .and_then(|q| q.choices.as_ref().map(|c| q.selected < c.options.len()))
        .unwrap_or(false);
    if !fixed {
        f.render_widget(Block::default().bg(p.panel), box_area);
        for i in y - 1..=y + num {
            draw(f, x, i, 1, "▎", active)
        }
        draw(f, x + 2, y, 1, "❯", active);
        for (i, line) in input.iter().skip(skip).take(num as usize).enumerate() {
            draw(f, x + 4, y + i as u16, width - 5, line, p.fg)
        }
        copy::draft(
            &mut a.copy,
            &a.input,
            &input,
            skip,
            Rect::new(x + 4, y, width - 5, num),
        );
        if a.input.is_empty() {
            let hint = if let Some(q) = &a.question {
                if picking {
                    shortcuts(width - 6, &["Or type your own answer…", "Or type here…"])
                } else if q.approval {
                    shortcuts(
                        width - 6,
                        &["Approve?  y / N  ·  Enter to confirm", "Approve?  y / N"],
                    )
                } else {
                    "Your answer…"
                }
            } else if a.png.is_some() {
                shortcuts(
                    width - 6,
                    &["Image attached · add a prompt…", "Add a prompt…"],
                )
            } else if a.switching() {
                shortcuts(
                    width - 6,
                    &["Queue a message for the next model…", "Queue message…"],
                )
            } else if a.task.is_some() {
                "Working…"
            } else if !a.b.has_model() {
                shortcuts(
                    width - 6,
                    &["Draft a prompt or type / for commands…", "Draft a prompt…"],
                )
            } else {
                shortcuts(
                    width - 6,
                    &["Ask Ultron to build, fix, or explain…", "Ask Ultron…"],
                )
            };
            draw(f, x + 5, y, width - 6, hint, p.sub);
        }
    }
    let top = if let Some(q) = &mut a.question {
        question::dock(
            f,
            &mut a.copy,
            q,
            if fixed { h - 2 } else { box_area.y },
            active,
            &p,
            a.feedback.question_phase(now),
        )
    } else {
        box_area.y
    };
    let body_y = if a.question.is_some() && h < 18 { 2 } else { 3 };
    let count = a
        .choices
        .len()
        .min(7)
        .min(top.saturating_sub(body_y) as usize);
    let mut bottom = top - count as u16;
    if a.question.is_none() && count == 0 {
        if let Some(latest) = a.pending.back()
            && bottom > body_y + 1
        {
            bottom -= 1;
            let room = width - pad * 2;
            let hint = if room >= 28 && a.can_edit_queued() {
                "↑ edit"
            } else {
                ""
            };
            let hint_width = hint.width() as u16;
            let preview = format!(
                "Queued ({})   {}",
                a.pending.len(),
                latest.replace('\n', " ")
            );
            draw(
                f,
                pad,
                bottom,
                room,
                &elide(&preview, room.saturating_sub(hint_width + 2)),
                accent,
            );
            draw(f, pad + room - hint_width, bottom, hint_width, hint, p.sub);
        }
        if a.compacting.is_none() {
            // Keep at least three transcript rows. The question picker and
            // completions own this space whenever they need the keyboard.
            let room = bottom.saturating_sub(body_y + 4);
            bottom -= todos::dock(
                f,
                Rect::new(pad, bottom - room, width - pad * 2, room),
                &a.todos,
                accent,
                &p,
                a.feedback.progress(now),
            );
        }
    }
    let mut body = Rect::new(x, body_y, width, bottom.saturating_sub(body_y + 1));
    if let Some((since, phase)) = a.compacting
        && body.height >= 2
        && a.scroll == 0
        && a.question.is_none()
        && a.choices.is_empty()
    {
        body.height -= 2;
        let tick = a.motion.then(|| (since.elapsed().as_millis() / 80) as u64);
        f.render_widget(
            compact_line(phase, tick, width, accent),
            Rect::new(x, body.bottom() + 1, width, 1),
        );
    }
    if body.height > 0 {
        if a.log.is_empty() {
            welcome(f, a, body, accent)
        } else {
            chat(
                f,
                a,
                body.inner(Margin {
                    horizontal: pad,
                    vertical: 0,
                }),
                accent,
                &p,
                a.feedback.notice_phase(now),
            )
        }
    }
    if count > 0 {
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
                    Color::Rgb(42, 42, 42)
                } else {
                    p.panel
                }),
                rect,
            );
            let c = if i == a.selected { accent } else { p.fg };
            if let Some(id) = cmd.strip_prefix("/import clanker ") {
                if width > 44 {
                    draw(f, x + 2, rect.y, width - 15, desc, c);
                    draw(f, x + width - 12, rect.y, 11, id, p.sub);
                } else {
                    draw(f, x + 2, rect.y, width.saturating_sub(3), desc, c);
                }
                continue;
            }
            let text = if cmd.starts_with("/import ") && cmd.len() > width as usize {
                desc
            } else {
                cmd
            };
            draw(f, x + 2, rect.y, width - 3, text, c);
            if width > 54 && cmd.len() < 23 {
                draw(f, x + 26, rect.y, width - 27, desc, p.sub)
            }
        }
    }
    let width = bounds.width;
    let footer = if let Some(q) = &a.question {
        question::footer(q, width)
    } else if !a.choices.is_empty() {
        "↑ ↓ navigate    Tab complete    ↵ choose".into()
    } else if let Some((since, _)) = a.compacting {
        format!("Compacting   {}s   ^C interrupt", since.elapsed().as_secs())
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
            } else if a
                .log
                .last()
                .is_some_and(|(role, _)| matches!(role.as_str(), "Thinking" | "You"))
            {
                "Thinking"
            } else {
                "Working"
            },
            a.elapsed.elapsed().as_secs()
        )
    } else if a.typing.as_ref().is_some_and(Typing::active) {
        "End  show full reply".into()
    } else if a.scroll > 0 {
        "PgDn  return to latest".into()
    } else if a.png.is_some() {
        "◈  PNG attached".into()
    } else if !a.b.has_model() {
        shortcuts(
            width,
            &[
                "↵ choose model    / commands    F8 settings",
                "↵ choose model   / commands",
                "↵ choose model",
            ],
        )
        .into()
    } else if width >= 113 {
        "↵ send    / commands    F5 compose    F7 models    F8 settings".into()
    } else if width >= 86 {
        "↵ send   / commands   F7 models   F8 settings".into()
    } else if width >= 50 {
        "↵ send   / commands".into()
    } else {
        "↵ send".into()
    };
    if a.question.is_some() {
        draw(f, pad, h - 1, width, &footer, p.sub);
    } else {
        let meter = if a.b.has_model() {
            context_meter(
                a.context,
                match width {
                    90.. => 32,
                    64.. => 23,
                    38.. => 12,
                    _ => 7,
                },
                accent,
                p.sub,
            )
        } else {
            Line::default()
        };
        let mw = meter.width() as u16;
        let room = width.saturating_sub(if mw == 0 { 0 } else { mw + 2 });
        let totals = a.usage.total();
        let status = if a.b.yolo {
            "YOLO".to_owned()
        } else if a.b.shell_approved() {
            "shell approved".into()
        } else if totals.has_estimate() {
            let price = crate::cost::price(&totals);
            if price.starts_with('<') {
                price
            } else {
                format!("~{price}")
            }
        } else if a.cache_read > 0 {
            format!("{} cached", a.cache_read)
        } else if a.tokens > 0 {
            format!("{} tokens", a.tokens)
        } else {
            "ask before shell".into()
        };
        let sw = status.width() as u16;
        let mut help_width = room;
        if sw + 2 <= room && (a.b.shell_approved() || sw + 2 + footer.width() as u16 <= room) {
            help_width -= sw + 2;
            draw(
                f,
                pad + room - sw,
                h - 1,
                sw,
                &status,
                if a.b.shell_approved() { accent } else { p.sub },
            );
        }
        draw(f, pad, h - 1, help_width, &footer, p.sub);
        if mw > 0 {
            f.render_widget(meter, Rect::new(bounds.right() - mw, h - 1, mw, 1));
        }
    }
    if !picking {
        f.set_cursor_position((x + 4 + column, y + (row - skip) as u16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_moves_whole_words_with_their_caret() {
        let text = "Try reconnecting";
        let (rows, row, col) = draft_rows(text, 7, 13);
        assert_eq!(rows, ["Try ", "reconnecting"]);
        assert_eq!((row, col), (1, 3));
        assert_eq!(draft_rows(text, 4, 13).1, 1);
        assert_eq!(draft_rows(text, 3, 13).1, 0);
        assert_eq!(draft_rows(text, text.len(), 12), (rows, 2, 0));
        let text = "A  界界\n\ne\u{301}👩‍💻ab";
        assert_eq!(
            draft_rows(text, text.len(), 4),
            (vec!["A  ", "界界", "", "e\u{301}👩‍💻a", "b"], 4, 1)
        );
        let text = "a abcdefghijk";
        let (rows, row, col) = draft_rows(text, 11, 5);
        assert_eq!(rows.concat(), text);
        assert_eq!((row, col), (2, 4));
        assert!(rows.iter().all(|s| s.width() <= 5));
    }

    #[test]
    fn gauge_drains_and_fits_narrow_widths() {
        for used in [0, 1, 33, 80, 99, 100, 108] {
            let c = ultron_core::ContextUsage {
                used,
                capacity: 100,
                history_bytes: false,
                estimated: true,
                compact_percent: 80,
            };
            for width in [7, 12, 23, 32] {
                let fallback = context_meter(
                    ultron_core::ContextUsage {
                        history_bytes: true,
                        estimated: false,
                        ..c
                    },
                    width,
                    CYAN,
                    SUB,
                );
                assert!(fallback.width() <= width as usize, "{fallback}");
                assert!(fallback.to_string().to_lowercase().starts_with('h'));
                let line = context_meter(c, width, CYAN, SUB);
                assert!(line.width() <= width as usize, "{line}");
                assert!(
                    line.to_string()
                        .contains(&format!("{}%", c.remaining_percent()))
                );
            }
        }
    }
    #[test]
    fn compact_frames_move_right_without_shifting_the_label() {
        let phase = ultron_core::Compaction::Summarizing {
            current: 1,
            total: 3,
        };
        for width in [22, 40, 96] {
            let a = compact_line(phase, Some(0), width, CYAN);
            let b = compact_line(phase, Some(3), width, CYAN);
            assert_eq!(a.width(), b.width());
            assert!(a.width() <= width as usize);
            assert!(a.to_string().contains("1/3"));
            if width >= 40 {
                assert_ne!(a, b);
                assert_eq!(a.to_string().chars().position(|c| c == '█'), Some(0));
                assert_eq!(b.to_string().chars().position(|c| c == '█'), Some(3));
            }
            assert_eq!(
                compact_line(phase, None, width, CYAN),
                compact_line(phase, None, width, CYAN)
            );
        }
    }
    #[test]
    fn loaded_skill_preview_keeps_instructions_in_activity() {
        let palette = Palette::new(&Default::default());
        let text =
            "Built in · bundled/skills/help/SKILL.md\nGuide the user.\n\n# Full instructions";
        for width in [22, 80] {
            let rows = format_entry("↳ load_skill", text, width, CYAN, &palette);
            let shown = rows.iter().map(ToString::to_string).collect::<String>();
            assert!(shown.contains("Guide the user.") && shown.contains("F3"));
            assert!(
                shown.contains("Built in")
                    && !shown.contains("bundled")
                    && !shown.contains("Full instructions")
            );
            assert!(rows.iter().all(|r| r.width() <= width as usize));
        }
    }
    #[test]
    fn every_visible_tool_has_a_result_or_an_empty_state() {
        let palette = Palette::new(&Default::default());
        for tool in ultron_core::builtin_tools().chain(["mcp_sample"]) {
            if crate::app::todo_tool(tool)
                || matches!(
                    tool,
                    "notify" | "ask_user" | "write_file" | "edit_file" | "append_file"
                )
            {
                continue;
            }
            for sample in ["ready", "", "  ", "Error: failed"] {
                let rows = format_entry(&format!("↳ {tool}"), sample, 80, CYAN, &palette);
                let shown = rows.iter().map(ToString::to_string).collect::<String>();
                assert!(!shown.trim().is_empty(), "{tool}");
                if !sample.trim().is_empty() {
                    assert!(shown.contains(sample), "{tool} {shown}");
                }
            }
        }
        assert_eq!(result_text("grep_search", ""), "No matches");
        assert!(!result_text("execute_shell", "ok\x1b[31m").contains('\x1b'));
    }
    #[test]
    fn severity_has_distinct_tints_and_neutral_defaults() {
        let palette = Palette::new(&Default::default());
        let mut colors = Vec::new();
        for level in ["Info", "Success", "Warning", "Error"] {
            let rows = format_entry(
                &format!("Notification · {level}"),
                "**Status**",
                32,
                CYAN,
                &palette,
            );
            assert_eq!(rows.len(), 4);
            assert!(rows[1].to_string().contains("Status"));
            let bg = rows[1].style.bg.unwrap();
            assert!(!colors.contains(&bg));
            colors.push(bg);
        }
        assert_eq!(palette.notification, Color::Rgb(32, 32, 32));
        assert_eq!(colors[0], blend(palette.notification, CYAN, 0.065));
        let render = |accent| {
            format_entry(
                "Notification · Info",
                "**Status** and `code`",
                40,
                accent,
                &palette,
            )
        };
        let violet = render(Color::Rgb(191, 160, 255));
        assert_eq!(violet.lines, render(CYAN).lines);
        assert_eq!(violet[1].spans[0].style.fg, Some(CYAN));
    }
    #[test]
    fn sent_prompts_use_the_input_background_and_keep_markdown_inside_padding() {
        let mut settings = ultron_core::Settings::default();
        settings.palette.insert("panel".into(), "#252525".into());
        let p = Palette::new(&settings);
        let lines = format_entry("You", "**Check** all tests again", 16, CYAN, &p);
        let area = Rect::new(0, 0, 16, lines.len() as u16);
        let mut buf = Buffer::empty(area);
        buf.set_style(area, Style::default().bg(BG));
        for (row, line) in lines.iter().enumerate() {
            line.render(Rect::new(0, row as u16, 16, 1), &mut buf);
        }
        assert_eq!(buf[(2, 1)].symbol(), "Y");
        assert_eq!(buf[(2, 2)].symbol(), "C");
        assert!(buf[(2, 2)].modifier.contains(Modifier::BOLD));
        for y in 0..area.height - 1 {
            assert!((0..16).all(|x| buf[(x, y)].bg == Color::Rgb(37, 37, 37)));
            assert!([0, 1, 14, 15].iter().all(|&x| buf[(x, y)].symbol() == " "));
        }
        assert_eq!(buf[(0, area.height - 1)].bg, BG);
    }

    #[test]
    fn notification_tints_each_wrapped_row_and_keeps_separator_black() {
        let mut settings = ultron_core::Settings::default();
        settings
            .palette
            .insert("notification".into(), "#1a2128".into());
        let palette = Palette::new(&settings);
        let lines = format_entry(
            "Notification",
            "**Tests** passed on the second run.",
            16,
            CYAN,
            &palette,
        );
        assert!(lines.len() > 2);
        let area = Rect::new(0, 0, 16, lines.len() as u16);
        let mut buf = Buffer::empty(area);
        buf.set_style(area, Style::default().bg(BG));
        for (row, line) in lines.iter().enumerate() {
            line.render(Rect::new(0, row as u16, 16, 1), &mut buf);
        }
        for y in [0, area.height - 2] {
            assert!((0..area.width).all(|x| buf[(x, y)].symbol() == " "));
        }
        for y in 0..area.height - 1 {
            assert!([0, 1, 14, 15].iter().all(|&x| buf[(x, y)].symbol() == " "));
        }
        assert_eq!(buf[(2, 1)].symbol(), "T");
        assert!(buf[(2, 1)].modifier.contains(Modifier::BOLD));
        for y in 0..area.height - 1 {
            for x in 0..area.width {
                assert_eq!(buf[(x, y)].bg, Color::Rgb(26, 33, 40));
            }
        }
        assert_eq!(buf[(0, area.height - 1)].bg, BG);
    }
    #[test]
    fn thinking_clips_only_after_five_rendered_rows_and_keeps_the_start() {
        let p = Palette::new(&Default::default());
        let text = format!("Opening {} end", "界".repeat(3000));
        let preview = format_entry("Thinking", &text, 23, CYAN, &p);
        assert_eq!(preview.len(), 7);
        let corner = preview[0].spans[0].style;
        assert!(corner.sub_modifier.contains(Modifier::BOLD));
        assert!(
            preview[0].spans[1]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert!(preview[1..6].iter().all(|row| row.spans[0].style == corner));
        assert!(preview[1].to_string().contains("Opening"));
        assert!(preview[5].to_string().ends_with('…'));
        assert!(preview.iter().all(|line| line.width() <= 23));
        let complete = format_entry("Thinking", "a\nb\nc\nd\ne", 23, CYAN, &p);
        assert!(!complete.iter().any(|row| row.to_string().contains('…')));
    }

    #[test]
    fn notification_parses_code_links_and_emphasis() {
        let lines = format_entry(
            "Notification",
            "*Done* in \x60src\x60 · [docs](https://example.org)",
            60,
            CYAN,
            &Palette::new(&Default::default()),
        );
        let spans = &lines[1].spans;
        assert!(
            spans
                .iter()
                .any(|s| s.content.contains("Done")
                    && s.style.add_modifier.contains(Modifier::ITALIC))
        );
        assert!(
            spans
                .iter()
                .any(|s| s.content == "src" && s.style.fg == Some(CYAN))
        );
        assert!(
            spans.iter().any(|s| s.content.contains("docs")
                && s.style.add_modifier.contains(Modifier::UNDERLINED))
        );
    }
    #[test]
    fn markdown_formats_inline_and_fenced_text_without_markup() {
        let p = Palette::new(&Default::default());
        let lines = format_entry(
            "Ultron",
            "# Result\n\n**bold** and *italic* with \x60code\x60\n\n~~~rust\nlet answer = 42;\n~~~",
            60,
            CYAN,
            &p,
        );
        let text = lines
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("bold and italic with code") && text.contains("let answer = 42;"),
            "{text}"
        );
        assert!(!text.contains("**") && !text.contains("~~~"));
        assert!(
            lines.iter().flat_map(|l| &l.spans).any(
                |s| s.content.contains("bold") && s.style.add_modifier.contains(Modifier::BOLD)
            )
        );
    }
}
