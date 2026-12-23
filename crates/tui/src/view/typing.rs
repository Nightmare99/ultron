//! Pace only the visible portion of already formatted Markdown. The full
//! response stays available to activity, selection and session storage.
use super::*;
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_millis(15);
const FRAMES: usize = 40;

#[derive(Default)]
pub(crate) struct Typing {
    // Cumulative cell counts, excluding the Ultron label.
    ends: Vec<usize>,
    visible: usize,
    from: usize,
    started: Option<Instant>,
}

impl Typing {
    pub fn push(&mut self, continuing: bool) {
        if !continuing {
            *self = Self::default();
        }
        if self.started.is_none() {
            self.from = self.visible;
            self.started = Some(Instant::now());
        }
    }

    pub fn active(&self) -> bool {
        self.started
            .is_some_and(|t| t.elapsed() < STEP * FRAMES as u32)
    }

    pub fn format(&mut self, lines: &[Line]) {
        self.ends.clear();
        let mut total = 0;
        for line in lines.iter().skip(1) {
            total += line.width();
            self.ends.push(total);
        }
    }

    // Return the number of visible rows and the width of the last partial row.
    pub fn advance(&mut self, now: Instant) -> Option<(usize, u16)> {
        let elapsed = now.saturating_duration_since(self.started?);
        let tick = 1 + (elapsed.as_millis() / STEP.as_millis()).min(FRAMES as u128) as usize;
        let total = self.ends.last().copied().unwrap_or(0);
        let span = total.saturating_sub(self.from);
        let step = tick.max(span.saturating_mul(tick).div_ceil(FRAMES));
        self.visible = self.visible.max(self.from.saturating_add(step)).min(total);
        if self.visible == total {
            self.started = None;
            return None;
        }
        let row = self.ends.partition_point(|&pos| pos < self.visible);
        let prev = if row == 0 { 0 } else { self.ends[row - 1] };
        Some((row + 2, (self.visible - prev) as u16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_monotonic_reveal_preserves_progress_across_chunks() {
        let mut t = Typing::default();
        t.push(false);
        let start = t.started.unwrap();
        t.format(&[Line::raw("Ultron"), Line::raw("abc"), Line::raw("de")]);
        assert_eq!(t.advance(start), Some((2, 1)));
        assert_eq!(t.advance(start + STEP * 3), Some((3, 1)));
        assert_eq!(t.advance(start + STEP * 4), None);
        t.push(true);
        let next = t.started.unwrap();
        t.format(&[Line::raw("Ultron"), Line::raw("abc"), Line::raw("defgh")]);
        assert_eq!(t.advance(next), Some((3, 3)));
        t.push(false);
        let start = t.started.unwrap();
        t.format(&[Line::raw("Ultron"), Line::raw("λ".repeat(12000))]);
        assert_eq!(t.advance(start + STEP * 19), Some((2, 6000)));
        assert_eq!(t.advance(start + STEP * FRAMES as u32), None);
    }
}
