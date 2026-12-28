//! Preserve logical line breaks when copying rendered terminal cells.
use super::*;

#[derive(Clone, Copy, Default)]
enum Join {
    #[default]
    Hard,
    Soft,
    // A space at the right edge was consumed by wrapping.
    Space,
}

#[derive(Clone, Copy)]
pub(crate) struct CopyRow {
    start: u16,
    end: u16,
    join: Join,
}

#[derive(Default)]
pub(super) struct Formatted {
    pub(super) lines: Vec<Line<'static>>,
    // Each rendered row records the boundary before it and any gutter.
    breaks: Vec<(Join, u16)>,
}

impl std::ops::Deref for Formatted {
    type Target = [Line<'static>];
    fn deref(&self) -> &Self::Target {
        &self.lines
    }
}

impl Formatted {
    pub(super) fn push(&mut self, line: Line<'static>) {
        self.lines.push(line);
        self.breaks.push((Join::Hard, 0));
    }
    pub(super) fn header(&mut self, line: Line<'static>) {
        self.lines.insert(0, line);
        self.breaks.insert(0, (Join::Hard, 0));
    }
    pub(super) fn truncate(&mut self, len: usize) {
        self.lines.truncate(len);
        self.breaks.truncate(len);
    }
    pub(super) fn extend(&mut self, other: Self) {
        self.lines.extend(other.lines);
        self.breaks.extend(other.breaks);
    }
    pub(super) fn wrap(&mut self, line: Line<'_>, width: usize) {
        wrap_into(line, width, |row, join| {
            self.lines.push(row);
            self.breaks.push((join, 0));
        });
    }
    pub(super) fn omit_gutter(&mut self, width: u16) {
        for (_, inset) in &mut self.breaks {
            *inset = width;
        }
    }
    pub(super) fn copy_row(&self, index: usize, x: u16, width: u16) -> CopyRow {
        let (join, inset) = self.breaks[index];
        CopyRow {
            start: x + inset,
            end: x + self.lines[index].width().min(width as usize) as u16,
            join,
        }
    }
}

// Draft wrapping never drops spaces. Use byte offsets into the draft to
// distinguish an explicit newline from a row split at the terminal edge.
pub(super) fn draft(
    copy: &mut [Option<CopyRow>],
    text: &str,
    rows: &[&str],
    skip: usize,
    area: Rect,
) {
    let mut offset = 0;
    let mut join = Join::Hard;
    for (i, row) in rows.iter().take(skip + area.height as usize).enumerate() {
        if i >= skip {
            copy[area.y as usize + i - skip] = Some(CopyRow {
                start: area.x,
                end: area.x + row.width().min(area.width as usize) as u16,
                join,
            });
        }
        offset += row.len();
        join = if text.as_bytes().get(offset) == Some(&b'\n') {
            offset += 1;
            Join::Hard
        } else {
            Join::Soft
        };
    }
}

pub(crate) fn wrap(line: Line<'_>, width: usize, out: &mut Vec<Line<'static>>) {
    wrap_into(line, width, |row, _| out.push(row));
}

// Wrap already styled text, retaining grapheme boundaries and code indentation.
// Materializing physical lines lets wheel scrolling use exactly the same layout.
fn wrap_into(line: Line<'_>, width: usize, mut emit: impl FnMut(Line<'static>, Join)) {
    let mut join = Join::Hard;
    use unicode_segmentation::UnicodeSegmentation;
    let mut current = Line::default();
    let mut used = 0;
    for span in line.spans {
        let style = line.style.patch(span.style);
        for word in span.content.split_word_bounds() {
            let n = word.width();
            if used > 0 && used + n > width && !word.trim().is_empty() && n <= width {
                emit(std::mem::take(&mut current), join);
                join = Join::Soft;
                used = 0;
            }
            for g in word.graphemes(true) {
                let n = g.width();
                if used + n > width {
                    emit(std::mem::take(&mut current), join);
                    join = Join::Soft;
                    used = 0;
                    if g == " " {
                        join = Join::Space;
                        continue;
                    }
                }
                if let Some(last) = current.spans.last_mut()
                    && last.style == style
                {
                    last.content.to_mut().push_str(g)
                } else {
                    current.push_span(Span::styled(g.to_owned(), style))
                }
                used += n;
            }
        }
    }
    emit(current, join);
}

pub(crate) fn selection(
    f: &mut Frame,
    a: (u16, u16),
    b: (u16, u16),
    highlight: bool,
    copy: &[Option<CopyRow>],
) -> String {
    if a == b {
        return String::new();
    }
    let (start, end) = (a.min(b), a.max(b));
    let area = f.area();
    let mut out = String::new();
    let buffer = f.buffer_mut();
    for row in start.0..=end.0.min(area.height.saturating_sub(1)) {
        let mut col = if row == start.0 { start.1 } else { 0 };
        let mut limit = if row == end.0 {
            end.1.saturating_add(1).min(area.width)
        } else {
            area.width
        };
        let info = copy.get(row as usize).copied().flatten();
        if let Some(info) = info {
            col = col.max(info.start);
            limit = limit.min(info.end);
        }
        if row != start.0 {
            match info.map(|r| r.join).unwrap_or(Join::Hard) {
                Join::Hard => out.push('\n'),
                Join::Space => out.push(' '),
                Join::Soft => {}
            }
        }
        let mut text = String::new();
        while col < limit {
            let cell = &mut buffer[(col, row)];
            if highlight {
                cell.set_bg(CYAN).set_fg(BG);
            }
            text.push_str(cell.symbol());
            col = col.saturating_add(cell.symbol().width().max(1) as u16);
        }
        out.push_str(if info.is_some() {
            &text
        } else {
            text.trim_end()
        });
    }
    out
}
