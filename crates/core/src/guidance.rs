//! Scope AGENTS.md by directory. Keep it out of transcript and compaction notes.
use super::*;
use std::io::Read;

const LIMIT: usize = 32 * 1024;
const NAMES: [&str; 2] = ["AGENTS.override.md", "AGENTS.md"];

#[derive(Default)]
pub(super) struct Guidance {
    personal: String,
    files: BTreeMap<PathBuf, String>,
    pending: Vec<PathBuf>,
}

fn load(directory: &Path, store: Option<&Store>) -> Option<String> {
    for name in NAMES {
        let path = directory.join(name);
        if let Some(s) = store
            && s.resolve_path(&path).is_err()
        {
            continue;
        }
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            continue;
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .ok()?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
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
        let cap = LIMIT / count.max(1);
        let mut text = clip(&self.personal, cap);
        for content in self.files.values() {
            text += &clip(content, cap);
        }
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
                if !NAMES.iter().any(|name| dir.join(name).is_file()) {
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
