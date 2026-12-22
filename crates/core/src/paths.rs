//! Path resolution and one-operation permissions for built-in file tools.
use super::*;
use std::path::Component;

impl Store {
    /// Resolve even a new file under a directory that doesn't exist yet.
    /// Normalizing before the workspace check also handles relative ../ targets.
    pub(super) fn resolve_path(&self, requested: &Path) -> Result<PathBuf> {
        let raw = self.root.join(requested);
        ensure!(
            raw.is_absolute(),
            "Expected an absolute or workspace-relative path"
        );
        ensure!(
            !raw.as_os_str()
                .to_string_lossy()
                .chars()
                .any(char::is_control),
            "Control character in path"
        );
        let mut path = PathBuf::new();
        for part in raw.components() {
            match part {
                Component::CurDir => continue,
                Component::ParentDir => {
                    path.pop();
                }
                _ => path.push(part),
            }
        }
        // macOS provides these standard directories as aliases under /private.
        // Only accept the known system targets. Keep arbitrary symlinks blocked.
        #[cfg(target_os = "macos")]
        for name in ["tmp", "var", "etc"] {
            let alias = Path::new("/").join(name);
            if let Ok(tail) = path.strip_prefix(&alias) {
                let target = Path::new("/private").join(name);
                if alias.canonicalize().is_ok_and(|p| p == target) {
                    path = target.join(tail);
                }
                break;
            }
        }
        let mut prefix = PathBuf::new();
        for part in path.components() {
            prefix.push(part);
            if !matches!(part, Component::Normal(_)) {
                continue;
            }
            ensure!(
                !part.as_os_str().eq_ignore_ascii_case(".git"),
                "Protected path"
            );
            match fs::symlink_metadata(&prefix) {
                Ok(meta) => {
                    ensure!(!meta.is_symlink(), "Protected symlink {}", prefix.display());
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        ensure!(
                            meta.file_attributes() & 0x400 == 0,
                            "Protected reparse point"
                        );
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        #[cfg(windows)]
        {
            // Store roots have verbatim Windows prefixes after canonicalization.
            let base = path
                .ancestors()
                .find(|p| p.exists())
                .context("Unknown drive")?;
            let mut resolved = base.canonicalize()?;
            if base != path {
                resolved.push(path.strip_prefix(base)?);
            }
            path = resolved;
        }
        self.check_protected(&path)?;
        Ok(path)
    }

    pub(super) fn check_protected(&self, path: &Path) -> Result<()> {
        let own_tree =
            self.root.starts_with(self.home.join("trees")) && path.starts_with(&self.root);
        ensure!(
            !path.starts_with(&self.home) || own_tree,
            "Private Ultron state"
        );
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let file = name.to_ascii_lowercase();
            ensure!(
                !matches!(
                    file.as_str(),
                    ".env" | "id_rsa" | "id_ed25519" | ".netrc" | ".npmrc"
                ) && !file.ends_with(".pem")
                    && (!file.starts_with(".env.") || file == ".env.example"),
                "Protected secret file"
            );
        }
        Ok(())
    }
}

impl Turn {
    pub(super) async fn file_target(
        &self,
        tool: &str,
        requested: &Path,
        preview: bool,
    ) -> Result<PathBuf> {
        let store = &self.app.store;
        let expanded;
        let requested = if let Ok(suffix) = requested.strip_prefix("~") {
            expanded = dirs::home_dir()
                .context("Home directory unavailable")?
                .join(suffix);
            expanded.as_path()
        } else {
            requested
        };
        let path = store.resolve_path(requested)?;
        if !self.app.yolo && !path.starts_with(&store.root) {
            let operation = match tool {
                "read_file" => "Read file",
                "outline_file" => "Read code outline",
                "list_directory" => "List directory",
                "grep_search" => "Search file contents recursively",
                "glob_search" => "Search file names recursively",
                "read_project_instructions" => "Read AGENTS.md in this directory",
                "edit_file" | "write_file" | "append_file" if preview => {
                    "Read file to preview changes"
                }
                "write_file" => "Create or replace file",
                "append_file" => "Append to file",
                "edit_file" => "Edit file",
                _ => bail!("Unknown file tool"),
            };
            let prompt = format!(
                "Allow access outside the workspace for this operation?\n\n{operation}\n{}\n\nWorkspace\n{}",
                path.display(),
                store.root.display()
            );
            self.ask(prompt, true).await?;
            // A symlink or directory can change while the user reviews the prompt.
            ensure!(
                store.resolve_path(requested)? == path,
                "Path changed during approval"
            );
        }
        Ok(path)
    }
}
