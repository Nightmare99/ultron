//! Presentation data for successful file operations. The model still receives a unified diff.
use super::*;
use similar::{ChangeTag, TextDiff};

#[derive(Debug, Clone, Hash, Serialize, Deserialize)]
pub struct FileUpdate {
    pub tool: String,
    pub path: String,
    pub action: String,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<DiffLine>,
    pub omitted: usize,
    pub preview: bool,
}
#[derive(Debug, Clone, Hash, Serialize, Deserialize)]
pub struct DiffLine {
    pub number: usize,
    pub sign: char,
    pub text: String,
    pub new_hunk: bool,
}
impl FileUpdate {
    pub fn summary(&self) -> String {
        format!(
            "{} {}  +{} -{}",
            self.action, self.path, self.added, self.removed
        )
    }
}
impl Change {
    pub fn review(&self) -> FileUpdate {
        let diff = TextDiff::from_lines(self.before.as_deref().unwrap_or(""), &self.after);
        self.describe(&diff, "edit_file", false, usize::MAX)
    }

    pub(super) fn report(&self, tool: &str, preview: bool) -> (String, FileUpdate) {
        let diff = TextDiff::from_lines(self.before.as_deref().unwrap_or(""), &self.after);
        let path = self.path.to_string_lossy();
        let raw = diff.unified_diff().header(&path, &path).to_string();
        let update = self.describe(&diff, tool, preview, 10);
        (raw, update)
    }
    fn describe(
        &self,
        diff: &TextDiff<'_, '_, '_, str>,
        tool: &str,
        preview: bool,
        limit: usize,
    ) -> FileUpdate {
        let mut lines = Vec::new();
        let (mut added, mut removed, mut total) = (0, 0, 0);
        for (group, hunk) in diff.grouped_ops(2).iter().enumerate() {
            let mut new_hunk = group > 0;
            for op in hunk {
                for line in diff.iter_changes(op) {
                    total += 1;
                    let sign = match line.tag() {
                        ChangeTag::Insert => {
                            added += 1;
                            '+'
                        }
                        ChangeTag::Delete => {
                            removed += 1;
                            '-'
                        }
                        ChangeTag::Equal => ' ',
                    };
                    if lines.len() >= limit {
                        continue;
                    }
                    let value = line.value().trim_end_matches(['\r', '\n']);
                    let text = if limit != usize::MAX && value.len() > 2048 {
                        format!("{}…", &value[..value.floor_char_boundary(2048)])
                    } else {
                        value.into()
                    };
                    lines.push(DiffLine {
                        number: line
                            .new_index()
                            .or_else(|| line.old_index())
                            .unwrap_or_default()
                            + 1,
                        sign,
                        text,
                        new_hunk,
                    });
                    new_hunk = false;
                }
            }
        }
        let action = if preview {
            "Preview"
        } else if self.before.is_none() {
            "Created"
        } else if added + removed == 0 {
            "Unchanged"
        } else if tool == "append_file" {
            "Appended"
        } else {
            "Updated"
        };
        FileUpdate {
            tool: tool.into(),
            path: self.path.display().to_string(),
            action: action.into(),
            added,
            removed,
            omitted: total - lines.len(),
            lines,
            preview,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn example(before: Option<&str>, after: &str) -> Change {
        Change {
            path: "src/demo.rs".into(),
            turn: "test".into(),
            before: before.map(String::from),
            after: after.into(),
        }
    }
    #[test]
    fn stats_cover_the_whole_file_even_when_the_snippet_is_short() {
        let c = example(None, &"a\n".repeat(3000));
        let (_, view) = c.report("write_file", false);
        assert_eq!(
            (view.action.as_str(), view.added, view.removed, view.omitted),
            ("Created", 3000, 0, 2990)
        );
        assert_eq!(c.review().lines.len(), 3000);
        assert_eq!(example(None, "").review().action, "Created");
        assert_eq!(example(Some("a"), "a").review().action, "Unchanged");
    }
    #[test]
    fn preview_distinguishes_line_numbers_and_does_not_claim_a_write() {
        let c = example(Some("old\nb\n"), "new\nb\n");
        let (raw, view) = c.report("edit_file", true);
        assert_eq!(view.action, "Preview");
        assert_eq!((view.added, view.removed), (1, 1));
        assert_eq!(
            view.lines
                .iter()
                .map(|l| (l.number, l.sign))
                .collect::<Vec<_>>(),
            [(1, '-'), (1, '+'), (2, ' ')]
        );
        assert!(raw.contains("-old\n+new"));
    }
}
