//! Scope AGENTS.md by directory. Keep it out of transcript and compaction notes.
use super::*;
use std::io::Read;

const LIMIT: usize = 32 * 1024;
const NAMES: [&str; 2] = ["AGENTS.override.md", "AGENTS.md"];

#[derive(Default)]
pub(super) struct Guidance {
    personal: String,
    nested: String,
    files: BTreeMap<PathBuf, String>,
    pending: Vec<PathBuf>,
}

// Prefer overrides, then exact spelling, with a deterministic tie-break on
// case-sensitive filesystems. Keep actual spelling for diagnostics.
fn priority(name: &str) -> Option<(usize, bool)> {
    NAMES
        .iter()
        .position(|n| n.eq_ignore_ascii_case(name))
        .map(|i| (i, NAMES[i] != name))
}

fn candidates(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut paths = entries
        .flatten()
        .filter_map(|entry| {
            let rank = priority(entry.file_name().to_str()?)?;
            entry
                .file_type()
                .ok()?
                .is_file()
                .then(|| (rank, entry.path()))
        })
        .collect::<Vec<_>>();
    paths.sort();
    paths.into_iter().map(|(_, path)| path).collect()
}

// List nested scopes without injecting unrelated projects' instructions.
// The file tools independently check *every* ancestor, even for ignored,
// newly created and unindexed directories.
fn nested_scopes(store: Store, cancel: CancellationToken) -> String {
    let allowed = store.clone();
    let walker = ignore::WalkBuilder::new(&store.root)
        .require_git(false)
        .hidden(false)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |e| {
            !e.path_is_symlink()
                && allowed.check_protected(e.path()).is_ok()
                && !matches!(
                    e.file_name().to_str(),
                    Some(".git" | "node_modules" | "target" | ".venv")
                )
        })
        .build();
    let mut dirs = std::collections::BTreeSet::new();
    for entry in walker.flatten().take(50000) {
        if cancel.is_cancelled() {
            return String::new();
        }
        if entry.depth() < 2
            || !entry.file_type().is_some_and(|t| t.is_file())
            || entry.file_name().to_str().and_then(priority).is_none()
        {
            continue;
        }
        if let Some(dir) = entry
            .path()
            .parent()
            .and_then(|p| p.strip_prefix(&store.root).ok())
        {
            dirs.insert(dir.to_owned());
        }
    }
    if dirs.is_empty() {
        return String::new();
    }
    let mut index = String::from(
        "\nNested project guidance applies under these directories. Inspect the relevant directory with file tools before working there.\n",
    );
    for path in dirs {
        let line = format!("{path:?}\n");
        if index.len() + line.len() > 4096 {
            index.push_str("…\n");
            break;
        }
        index += &line;
    }
    index
}
fn load(directory: &Path, store: Option<&Store>) -> Option<String> {
    for path in candidates(directory) {
        if let Some(s) = store
            && (s.resolve_path(&path).is_err() || s.check_protected(&path).is_err())
        {
            continue;
        }
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            continue;
        }
        let mut bytes = Vec::new();
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        if file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        if !text.trim().is_empty() {
            let scope = if store.is_some() {
                "Project guidance for this directory and descendants"
            } else {
                "Personal guidance for all projects"
            };
            return Some(format!(
                "\n{scope} from {}\n{}\n",
                path.display(),
                clip(&text, LIMIT)
            ));
        }
    }
    None
}

impl Guidance {
    fn discover(&mut self, s: &Store, dir: &Path) {
        let mut dirs = dir
            .ancestors()
            .take_while(|p| p.starts_with(&s.root))
            .collect::<Vec<_>>();
        dirs.reverse();
        for directory in dirs {
            if !self.files.contains_key(directory)
                && let Some(text) = load(directory, Some(s))
            {
                self.files.insert(directory.into(), text);
                self.pending.push(directory.into());
            }
        }
    }
    pub(super) fn render(&mut self) -> String {
        self.pending.clear();
        let count = self.files.len() + usize::from(!self.personal.is_empty());
        let cap = LIMIT.saturating_sub(self.nested.len()) / count.max(1);
        let mut text = clip(&self.personal, cap);
        for content in self.files.values() {
            text += &clip(content, cap);
        }
        text += &self.nested;
        text
    }
}

impl Turn {
    pub(super) async fn start_guidance(&self) {
        let s = &self.app.store;
        let mut guides = Guidance {
            personal: load(&s.home, None).unwrap_or_default(),
            ..Default::default()
        };
        // A subdirectory invocation must not silently grant access above cwd.
        if let Some(root) = s.root.ancestors().find(|dir| dir.join(".git").exists()) {
            let mut ancestors = s
                .root
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
                .collect::<Vec<_>>();
            ancestors.reverse();
            for dir in ancestors {
                if candidates(dir).is_empty() {
                    continue;
                }
                if !self.app.yolo {
                    let answer = self
                        .question(
                            format!(
                                "Load AGENTS.md guidance outside the workspace?\n{}",
                                dir.display()
                            ),
                            true,
                            None,
                        )
                        .await;
                    if answer.is_err() {
                        continue;
                    }
                }
                if let Some(text) = load(dir, Some(s)) {
                    guides.files.insert(dir.into(), text);
                }
            }
        }
        guides.discover(s, &s.root);
        let store = s.clone();
        let cancel = self.cancel.clone();
        guides.nested = tokio::task::spawn_blocking(move || nested_scopes(store, cancel))
            .await
            .unwrap_or_default();
        *self.guidance.lock().unwrap() = guides;
    }

    pub(super) fn enter_directory(&self, dir: &Path, writing: bool) -> Result<()> {
        let mut guides = self.guidance.lock().unwrap();
        guides.discover(&self.app.store, dir);
        if writing && guides.pending.iter().any(|scope| dir.starts_with(scope)) {
            bail!(
                "New scoped project instructions apply. Review them before retrying this edit. No file was changed."
            );
        }
        Ok(())
    }
}
