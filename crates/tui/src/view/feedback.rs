//! Short, event-driven accents. Only colors change, so wrapping, copy
//! positions and the cursor are identical on every frame.
use super::*;
use std::time::{Duration, Instant};
use ultron_core::Todo;

const QUESTION: Duration = Duration::from_millis(200);
const NOTICE: Duration = Duration::from_millis(160);
const PLAN: Duration = Duration::from_millis(240);

#[derive(Default)]
pub(crate) struct Feedback {
    pub question: Option<Instant>,
    pub notice: Option<(usize, Instant)>,
    fill: Option<Fill>,
}

struct Fill {
    start: Instant,
    from: f32,
    to: f32,
}

fn phase(now: Instant, start: Instant, duration: Duration) -> Option<f32> {
    let elapsed = now.saturating_duration_since(start);
    (elapsed < duration).then(|| elapsed.div_duration_f32(duration))
}

impl Feedback {
    pub fn plan(&mut self, before: &[Todo], after: &[Todo], now: Instant) {
        let done = |items: &[Todo]| items.iter().filter(|t| t.status == "completed").count();
        let (old, new) = (done(before), done(after));
        if old == new && before.len() == after.len() {
            return;
        }
        // A new plan or a reopened item should reset the meter immediately.
        let from = old as f32 / before.len().max(1) as f32;
        let to = new as f32 / after.len().max(1) as f32;
        self.fill = (new > old && to > from).then(|| Fill {
            start: now,
            from: self.progress(now).unwrap_or(from),
            to,
        });
    }

    pub fn active(&self, now: Instant) -> bool {
        self.question_phase(now).is_some()
            || self.notice_phase(now).is_some()
            || self.progress(now).is_some()
    }

    pub(super) fn question_phase(&self, now: Instant) -> Option<f32> {
        phase(now, self.question?, QUESTION)
    }

    pub(super) fn notice_phase(&self, now: Instant) -> Option<(usize, f32)> {
        let (index, start) = self.notice?;
        Some((index, phase(now, start, NOTICE)?))
    }

    pub(super) fn progress(&self, now: Instant) -> Option<f32> {
        let fill = self.fill.as_ref()?;
        let t = phase(now, fill.start, PLAN)?;
        Some(fill.from + (fill.to - fill.from) * t)
    }
}

// A narrow glint travels down the rail once. The tail leaves the last
// cell before the timer expires, including on a two-row permission prompt.
pub(super) fn rail(tone: Color, row: usize, height: usize, phase: f32) -> Color {
    let radius = (height as f32 * 0.32).max(1.4);
    let head = phase * (height.saturating_sub(1) as f32 + radius);
    let intensity = (1.0 - (row as f32 - head).abs() / radius).max(0.0);
    blend(tone, Color::Rgb(255, 255, 255), 0.66 * intensity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pass_leaves_the_resting_color_and_no_active_clock() {
        let start = Instant::now();
        let fx = Feedback {
            question: Some(start),
            notice: Some((4, start)),
            ..Default::default()
        };
        assert_eq!(fx.notice_phase(start), Some((4, 0.0)));
        assert!(fx.notice_phase(start + NOTICE).is_none());
        assert!(fx.active(start + NOTICE));
        assert!(!fx.active(start + QUESTION));
        for height in [2, 5, 12] {
            assert_ne!(rail(CYAN, 0, height, 0.0), CYAN);
            let mut last = 0;
            for tick in 0..=20 {
                let colors = (0..height)
                    .map(|i| rail(CYAN, i, height, tick as f32 / 20.0))
                    .collect::<Vec<_>>();
                let head = colors
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, c)| if let Color::Rgb(r, _, _) = c { *r } else { 0 })
                    .unwrap()
                    .0;
                assert!(head >= last);
                last = head;
                if tick == 20 {
                    assert!(colors.iter().all(|&c| c == CYAN));
                }
            }
        }
    }

    #[test]
    fn repeated_reads_and_fast_completions_never_rewind_the_meter() {
        let tasks = |n| {
            (0..4)
                .map(|i| Todo {
                    content: i.to_string(),
                    status: if i < n { "completed" } else { "pending" }.into(),
                    active_form: None,
                })
                .collect::<Vec<_>>()
        };
        let start = Instant::now();
        let mut fx = Feedback::default();
        fx.plan(&tasks(0), &tasks(2), start);
        let mid = start + PLAN / 2;
        assert_eq!(fx.progress(mid), Some(0.25));
        fx.plan(&tasks(2), &tasks(2), mid);
        assert_eq!(fx.progress(mid), Some(0.25));
        fx.plan(&tasks(2), &tasks(4), mid);
        assert_eq!(fx.progress(mid), Some(0.25));
        assert_eq!(fx.progress(mid + PLAN / 2), Some(0.625));
        assert!(!fx.active(mid + PLAN));
        fx.plan(&tasks(4), &tasks(1), mid);
        assert!(!fx.active(mid));
    }
}
