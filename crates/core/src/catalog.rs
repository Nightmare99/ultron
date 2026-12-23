//! Read installed extensions on demand. Bundled entries are part of the binary.
use super::*;

pub struct Entry {
    pub path: PathBuf,
    pub source: &'static str,
    pub meta: V,
    pub text: String,
}
impl Entry {
    pub fn description(&self) -> &str {
        self.meta["description"].as_str().unwrap_or("").trim()
    }

    fn parse(path: PathBuf, source: &'static str, raw: &str) -> Option<(String, Self)> {
        let normalized = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let raw = normalized.trim();
        let (meta, body) = if let Some(rest) = raw.strip_prefix("---\n") {
            let (yaml, tail) = rest.split_once("\n---\n")?;
            let data: V = serde_yaml::from_str(yaml).ok()?;
            if !data.is_object() {
                return None;
            }
            (data, tail.trim())
        } else {
            (V::Null, raw)
        };
        let file = path.file_name()?.to_str()?;
        let fallback = if matches!(file, "SKILL.md" | "AGENT.md") {
            path.parent()?.file_name()?
        } else {
            path.file_stem()?
        };
        let name = meta["name"].as_str().unwrap_or(fallback.to_str()?).trim();
        if name.is_empty() || name.contains(char::is_control) || body.is_empty() {
            return None;
        }
        Some((
            name.into(),
            Self {
                path,
                source,
                meta,
                text: body.to_owned(),
            },
        ))
    }
}
const BUILTINS: &[(&str, &str, &str)] = &[
    (
        "skills",
        "skills/skill-creation/SKILL.md",
        include_str!("../bundled/skills/skill-creation/SKILL.md"),
    ),
    (
        "skills",
        "skills/agent-creation/SKILL.md",
        include_str!("../bundled/skills/agent-creation/SKILL.md"),
    ),
    (
        "skills",
        "skills/workflow-creation/SKILL.md",
        include_str!("../bundled/skills/workflow-creation/SKILL.md"),
    ),
    (
        "agents",
        "agents/reviewer.md",
        include_str!("../bundled/agents/reviewer.md"),
    ),
];

fn files(base: &Path, kind: &str, boundary: &Path) -> Vec<PathBuf> {
    let root = base.join(kind);
    let mut paths = Vec::new();
    if !root.canonicalize().is_ok_and(|p| p.starts_with(boundary)) {
        return paths;
    }
    let Ok(children) = fs::read_dir(&root) else {
        return paths;
    };
    for child in children.flatten() {
        let path = child.path();
        match kind {
            "skills" if path.is_dir() => {
                // Do not let a project skill link enroll unrelated external trees.
                let Ok(dir) = path.canonicalize() else {
                    continue;
                };
                if !dir.starts_with(boundary) {
                    continue;
                }
                for item in ignore::WalkBuilder::new(dir)
                    .standard_filters(false)
                    .hidden(true)
                    .filter_entry(|e| {
                        !matches!(
                            e.file_name().to_str(),
                            Some("node_modules" | "target" | "vendor")
                        )
                    })
                    .build()
                    .flatten()
                {
                    if item.file_name() == "SKILL.md"
                        && item.file_type().is_some_and(|ty| ty.is_file())
                    {
                        paths.push(item.into_path());
                    }
                }
            }
            "agents" if path.is_dir() => paths.push(path.join("AGENT.md")),
            _ if path.extension().is_some_and(|ext| ext == "md") => paths.push(path),
            _ => {}
        }
    }
    paths.sort();
    paths
}
impl Store {
    pub fn catalog(&self, kind: &str) -> BTreeMap<String, Entry> {
        let mut entries = BTreeMap::new();
        if !matches!(kind, "skills" | "agents" | "workflows") {
            return entries;
        }
        let home = dirs::home_dir().unwrap_or_default();
        for (base, source, prefix) in [
            (self.root.join(".ultron"), "Project · .ultron", "project"),
            (
                self.root.join(".agents"),
                "Project · .agents",
                "project-shared",
            ),
            (
                self.root.join(".clanker"),
                "Project · .clanker",
                "project-clanker",
            ),
            (self.home.clone(), "Personal · .ultron", "personal"),
            (home.join(".agents"), "Personal · .agents", "shared"),
            (home.join(".clanker"), "Personal · .clanker", "clanker"),
        ] {
            let boundary = if prefix.starts_with("project") {
                self.root.clone()
            } else {
                let Ok(dir) = base.canonicalize() else {
                    continue;
                };
                dir
            };
            for path in files(&base, kind, &boundary) {
                if !path.canonicalize().is_ok_and(|p| p.starts_with(&boundary)) {
                    continue;
                }
                if !path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= 2_000_000)
                {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&path)
                    && let Some((name, entry)) = Entry::parse(path, source, &raw)
                {
                    // Preserve alternate definitions. Clanker's personal starter
                    // skills describe Clanker paths, so qualify those explicitly.
                    let legacy = prefix == "clanker"
                        && BUILTINS.iter().any(|(k, path, _)| {
                            *k == kind && path.split('/').nth(1) == Some(name.as_str())
                        });
                    let key = if entries.contains_key(&name) || legacy {
                        format!("{prefix}:{name}")
                    } else {
                        name
                    };
                    entries.entry(key).or_insert(entry);
                }
            }
        }
        for &(section, path, raw) in BUILTINS {
            if section == kind
                && let Some((name, entry)) =
                    Entry::parse(Path::new("bundled").join(path), "Built in", raw)
            {
                let key = if entries.contains_key(&name) {
                    format!("builtin:{name}")
                } else {
                    name
                };
                entries.entry(key).or_insert(entry);
            }
        }
        entries
    }
    pub fn invocation<'a>(&self, kind: &str, command: &'a str) -> Result<(String, Entry, &'a str)> {
        let command = command.trim();
        let (name, entry) = self
            .catalog(kind)
            .into_iter()
            .filter(|(name, _)| {
                command
                    .get(..name.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(name))
                    && ((kind == "skills" && name.len() == command.len())
                        || command[name.len()..].starts_with(char::is_whitespace))
            })
            .max_by_key(|(name, _)| name.len())
            .with_context(|| format!("Choose a name from /{kind} and provide a task"))?;
        let task = command[name.len()..].trim();
        Ok((name, entry, task))
    }
    pub fn entry(&self, kind: &str, name: &str) -> Result<Entry> {
        let mut entries = self.catalog(kind);
        entries
            .remove(name)
            .or_else(|| {
                entries
                    .into_iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v)
            })
            .with_context(|| format!("No entry named {name} in /{kind}"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtins_are_valid_and_installed_skills_can_override_them() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::new(tmp.path().into(), tmp.path().join("home")).unwrap();
        for &(kind, path, text) in BUILTINS {
            let (name, e) = Entry::parse(path.into(), "Built in", text).unwrap();
            assert!(!e.description().is_empty());
            assert!(s.catalog(kind).contains_key(&name));
        }
        for (base, body) in [
            (".agents/skills/pack/subskills/demo", "Shared"),
            (".ultron/skills/demo", "Local"),
        ] {
            let dir = s.root.join(base);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("SKILL.md"),
                format!("---\r\nname: skill-creation\r\ndescription: Demo\r\n---\r\n{body}"),
            )
            .unwrap();
            assert_eq!(s.entry("skills", "SKILL-CREATION").unwrap().text, body);
        }
        assert_eq!(s.invocation("skills", "skill-creation").unwrap().2, "");
        assert_eq!(
            s.invocation("skills", "skill-creation  Make a review skill")
                .unwrap()
                .2,
            "Make a review skill"
        );
        assert!(s.invocation("agents", "reviewer").is_err());
        assert!(Entry::parse("unsafe.md".into(), "test", "---\ntools: [\n---\ninvalid").is_none());
    }
}
