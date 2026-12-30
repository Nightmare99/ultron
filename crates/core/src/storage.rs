use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelOptions {
    pub base_url: String,
    pub key_env: String,
    pub max_input_tokens: Option<usize>,
    pub max_tokens: Option<u64>,
    pub timeout: Option<u64>,
    pub temperature: Option<f64>,
    pub endpoint: String,
    /// USD per million tokens. None means unpriced, zero means free.
    pub cost_input: Option<f64>,
    pub cost_output: Option<f64>,
    pub cost_cache_read: Option<f64>,
    pub cost_cache_creation: Option<f64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub logging: Logging,
    pub subagents: AgentLimits,
    pub model: String,
    pub models: BTreeMap<String, String>,
    pub effort: BTreeMap<String, String>,
    pub max_turns: usize,
    pub foreground_promote_after_seconds: u64,
    pub compaction_model: String,
    pub compact_bytes: usize,
    pub compact_percent: usize,
    pub keep_recent_turns: usize,
    pub theme: String,
    pub logo_color: String,
    pub logo: String,
    pub options: BTreeMap<String, ModelOptions>,
    pub palette: BTreeMap<String, String>,
    pub motion: bool,
    pub check_updates: bool,
    pub mcp: BTreeMap<String, V>,
    pub disabled_tools: Vec<String>,
    pub blocked_commands: Vec<String>,
    pub banner: Option<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            logging: Default::default(),
            subagents: Default::default(),
            model: String::new(),
            models: Default::default(),
            effort: Default::default(),
            max_turns: 80,
            foreground_promote_after_seconds: 30,
            compaction_model: String::new(),
            compact_bytes: 320000,
            compact_percent: 80,
            keep_recent_turns: 4,
            theme: "cyan".into(),
            logo_color: "accent".into(),
            logo: "face".into(),
            options: Default::default(),
            palette: Default::default(),
            motion: true,
            check_updates: true,
            mcp: Default::default(),
            disabled_tools: vec![],
            blocked_commands: vec![],
            banner: None,
        }
    }
}
#[derive(Clone, Deserialize, Debug)]
pub struct Todo {
    pub content: String,
    pub status: String,
    pub active_form: Option<String>,
}

#[derive(Clone)]
pub struct Store {
    pub home: PathBuf,
    pub root: PathBuf,
    pub workspace: PathBuf,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub model: String,
    pub updated: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    pub transcript: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) activity: Vec<(usize, Activity)>,
    pub(super) history: Vec<Message>,
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Change {
    pub turn: String,
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: String,
}
impl Change {
    pub fn diff(&self) -> String {
        similar::TextDiff::from_lines(self.before.as_deref().unwrap_or(""), &self.after)
            .unified_diff()
            .header(
                &self.path.display().to_string(),
                &self.path.display().to_string(),
            )
            .to_string()
    }
}
pub(super) fn write(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path.parent().context("missing directory")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.flush()?;
    tmp.persist(path)?;
    Ok(())
}
pub(super) fn read<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    if !path.try_exists()? {
        return Ok(T::default());
    }
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("Invalid {}", path.display()))
}
pub(super) fn valid(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid identifier"
    );
    Ok(())
}

/// A one-line display title, including for memories saved before titles existed.
pub fn memory_title(data: &V) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let text = data["title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| data["text"].as_str())
        .or_else(|| data["content"].as_str())
        .or_else(|| data["replacement"].as_str())
        .unwrap_or("");
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut graphemes = line.graphemes(true);
    let mut title: String = graphemes.by_ref().take(72).collect();
    if graphemes.next().is_some() {
        title.push('…');
    }
    title.replace('\t', " ")
}

impl Store {
    pub fn current() -> Result<Self> {
        Self::new(
            std::env::current_dir()?,
            std::env::var_os("ULTRON_HOME")
                .map(PathBuf::from)
                .unwrap_or(
                    dirs::home_dir()
                        .context("No home directory")?
                        .join(".ultron"),
                ),
        )
    }
    pub fn new(root: PathBuf, home: PathBuf) -> Result<Self> {
        let root = root.canonicalize()?;
        fs::create_dir_all(&home)?;
        let home = home.canonicalize()?;
        let hash = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
        let workspace = home.join("workspaces").join(&hash[..20]);
        fs::create_dir_all(&workspace)?;
        let store = Self {
            root,
            home,
            workspace,
        };
        store.prepare_sessions()?;
        Ok(store)
    }
    /// The complete plan for a session in the current workspace.
    pub fn todos(&self, session: &str) -> Result<Vec<Todo>> {
        valid(session)?;
        read(&self.workspace.join(format!("{session}-todos.json")))
    }
    pub fn settings(&self) -> Result<Settings> {
        read(&self.home.join("config.json"))
    }
    pub fn configure(&self, s: &Settings) -> Result<()> {
        write(&self.home.join("config.json"), s)
    }
    pub fn model_info(&self, target: &str) -> V {
        let Some((provider, name)) = target.split_once(':') else {
            return V::Null;
        };
        if !matches!(provider, "chatgpt" | "copilot" | "antigravity") {
            return V::Null;
        }
        read::<V>(&self.home.join(format!("{provider}.json"))).unwrap_or_default()["models"][name]
            .clone()
    }
    pub fn efforts(&self, target: &str) -> Vec<String> {
        effort::levels(target, &self.model_info(target))
    }
    pub fn models(&self) -> Vec<String> {
        let mut names = Vec::new();
        for p in ["chatgpt", "copilot", "antigravity"] {
            names.extend(
                read::<Vec<String>>(&self.home.join(format!("{p}-models.json")))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|name| {
                        name.split_once(':')
                            .is_some_and(|(provider, id)| provider == p && !id.trim().is_empty())
                    }),
            )
        }
        names
    }
    pub fn logout(&self, p: &str) -> Result<()> {
        ensure!(
            matches!(p, "chatgpt" | "copilot" | "antigravity"),
            "Unknown account"
        );
        let mut settings = self.settings()?;
        let target = settings
            .models
            .get(&settings.model)
            .unwrap_or(&settings.model);
        if target
            .split_once(':')
            .is_some_and(|(provider, _)| provider == p)
        {
            settings.model.clear();
            self.configure(&settings)?;
        }
        for suffix in [".json", "-models.json"] {
            let path = self.home.join(format!("{p}{suffix}"));
            if path.exists() {
                fs::remove_file(path)?
            }
        }
        Ok(())
    }
    fn memory_files(&self) -> [PathBuf; 2] {
        [
            self.workspace.join("memory.json"),
            self.home.join("memory.json"),
        ]
    }
    pub fn memories(&self, query: &str) -> Result<String> {
        self.find_memories(query, "", usize::MAX)
    }
    pub(super) fn find_memories(&self, query: &str, tags: &str, limit: usize) -> Result<String> {
        let wanted = tags
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut matches = vec![];
        for file in self.memory_files() {
            for item in read::<Vec<V>>(&file)? {
                let tags = item["tags"].as_str().unwrap_or("").trim();
                if !wanted.is_empty()
                    && !tags
                        .split(',')
                        .any(|s| wanted.contains(&s.trim().to_lowercase()))
                {
                    continue;
                }
                let suffix = if tags.is_empty() {
                    String::new()
                } else {
                    format!("  [{tags}]")
                };
                let text = item["text"].as_str().unwrap_or("");
                let title = memory_title(&item);
                let label = if !title.is_empty() && !text.starts_with(title.trim_end_matches('…'))
                {
                    format!("{title} · ")
                } else {
                    String::new()
                };
                let line = format!(
                    "{}  {}  {label}{text}{suffix}\n",
                    item["id"].as_str().unwrap_or(""),
                    item["scope"].as_str().unwrap_or("workspace"),
                );
                let searchable = line.to_lowercase();
                if terms.iter().all(|term| searchable.contains(term)) {
                    matches.push((item["updated"].as_u64().unwrap_or_default(), line));
                }
            }
        }
        matches.reverse();
        matches.sort_by_key(|(updated, _)| std::cmp::Reverse(*updated));
        Ok(matches
            .into_iter()
            .take(limit)
            .map(|(_, line)| line)
            .collect())
    }
    pub fn memory(&self, op: &str, mut data: V) -> Result<String> {
        ensure!(data.is_object(), "Expected memory arguments");
        if data["text"].is_null() {
            data["text"] = data[if op == "remember" {
                "content"
            } else {
                "replacement"
            }]
            .clone();
        }
        if data["id"].is_null() {
            data["id"] = data["memory_id"].clone();
        }
        if let Some(map) = data.as_object_mut() {
            for key in ["content", "replacement", "memory_id", "history"] {
                map.remove(key);
            }
        }
        data["updated"] = json!(now());
        let _guard = self.profile_lock()?;
        for (i, file) in self.memory_files().iter().enumerate() {
            let mut items: Vec<V> = read(file)?;
            if op == "remember" {
                if (data["scope"] == "global") != (i == 1) {
                    continue;
                }
                let key = id();
                data["id"] = json!(key);
                ensure!(
                    data["text"].as_str().is_some_and(|t| !t.trim().is_empty()),
                    "Missing text"
                );
                data["title"] = json!(memory_title(&data));
                data["scope"] = json!(if i == 1 { "global" } else { "workspace" });
                items.push(data);
                write(file, &items)?;
                return Ok(key);
            }
            if let Some(pos) = items.iter().position(|x| x["id"] == data["id"]) {
                let title = memory_title(&items[pos]);
                if op == "forget" {
                    items.remove(pos);
                } else {
                    ensure!(
                        data["text"].as_str().is_some_and(|s| !s.trim().is_empty()),
                        "Missing text"
                    );
                    let prior = json!({"text":items[pos]["text"],"title":items[pos]["title"],"evidence":items[pos]["evidence"],"updated":items[pos]["updated"]});
                    let mut history = items[pos]["history"]
                        .take()
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    history.push(prior);
                    items[pos]["history"] = json!(history);
                    items[pos]["updated"] = data["updated"].clone();
                    if data["evidence"].is_string() {
                        items[pos]["evidence"] = data["evidence"].clone();
                    }
                    items[pos]["text"] = data["text"].clone();
                    items[pos]["title"] = json!(memory_title(&data));
                }
                write(file, &items)?;
                return Ok(if op == "forget" {
                    format!("Forgot {title}")
                } else {
                    format!("Updated {}", memory_title(&items[pos]))
                });
            }
        }
        bail!("Unknown memory")
    }
    pub fn changes(&self, key: &str) -> Result<Vec<Change>> {
        valid(key)?;
        read(&self.workspace.join(format!("{key}-changes.json")))
    }
    pub(super) fn record(&self, key: &str, c: Change) -> Result<()> {
        let mut changes = self.changes(key)?;
        changes.push(c);
        write(
            &self.workspace.join(format!("{key}-changes.json")),
            &changes,
        )
    }
    pub fn undo(&self, key: &str, turn: bool) -> Result<String> {
        let mut list = self.changes(key)?;
        let selected = list.last().context("Nothing to undo")?.clone();
        let index = list.len() - 1;
        self.revert(key, &mut list, index, &selected, turn)
    }
    pub fn undo_at(
        &self,
        key: &str,
        index: usize,
        selected: &Change,
        turn: bool,
    ) -> Result<String> {
        let mut list = self.changes(key)?;
        self.revert(key, &mut list, index, selected, turn)
    }
    fn revert(
        &self,
        key: &str,
        list: &mut Vec<Change>,
        index: usize,
        selected: &Change,
        turn: bool,
    ) -> Result<String> {
        ensure!(
            list.get(index) == Some(selected),
            "Changes have been updated. Reopen the changes panel."
        );
        let targets: Vec<_> = list
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, c)| (i == index || (turn && c.turn == selected.turn)).then_some(i))
            .collect();
        // Preflight the complete group, including repeated edits to one file.
        let mut expected: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
        for &i in &targets {
            let c = &list[i];
            ensure!(
                !list[i + 1..]
                    .iter()
                    .any(|later| later.path == c.path && (!turn || later.turn != selected.turn)),
                "Undo the newer edit to {} first",
                c.path.display()
            );
            let path = self.change_path(&c.path)?;
            let actual = match expected.remove(&path) {
                Some(v) => v,
                None => Some(fs::read_to_string(&path)?),
            };
            ensure!(
                actual.as_ref() == Some(&c.after),
                "File changed since edit. Refusing to overwrite {}",
                path.display()
            );
            expected.insert(path, c.before.clone());
        }
        let mut count = 0;
        for i in targets {
            let c = &list[i];
            let path = self.change_path(&c.path)?;
            ensure!(
                fs::read_to_string(&path)? == c.after,
                "File changed since edit. Refusing to overwrite {}",
                path.display()
            );
            if let Some(old) = &c.before {
                fs::write(&path, old)?
            } else {
                fs::remove_file(path)?
            }
            list.remove(i);
            count += 1;
            write(&self.workspace.join(format!("{key}-changes.json")), &list)?;
        }
        Ok(format!("Undid {count} edit(s)"))
    }
    // Worktree snapshotting must always stay inside the workspace.
    pub(super) fn path(&self, rel: impl AsRef<Path>) -> Result<PathBuf> {
        let path = self.resolve_path(rel.as_ref())?;
        ensure!(path.starts_with(&self.root), "Outside workspace");
        Ok(path)
    }

    // External edits are recorded with the exact absolute path that was approved.
    // Never reinterpret a relative history entry as a path outside this workspace.
    fn change_path(&self, path: &Path) -> Result<PathBuf> {
        if path.is_relative() {
            return self.path(path);
        }
        let resolved = self.resolve_path(path)?;
        ensure!(resolved == path, "Recorded path changed since edit");
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn an_unconfigured_turn_is_rejected_before_creating_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into(), temp.path().join("profile")).unwrap();
        assert!(store.settings().unwrap().model.is_empty());
        assert!(store.models().is_empty());
        let mut backend = Backend::open(store).unwrap();
        backend.model.clear();
        assert!(backend.models().is_empty());
        let (tx, mut rx) = channel();
        let result = backend.turn("draft".into(), None, tx).await.unwrap_err();
        assert!(result.to_string().contains("No model selected"));
        assert!(rx.try_recv().is_err());
        assert!(backend.store.sessions().unwrap().is_empty());
        assert!(backend.store.command_history().unwrap().is_empty());
    }

    #[test]
    fn catalogs_include_only_named_models_and_logout_clears_the_active_selection() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into(), temp.path().join("profile")).unwrap();
        write(
            &store.home.join("copilot-models.json"),
            &["copilot:a", "copilot:a", "copilot:", " ", "copilot:b"],
        )
        .unwrap();
        let mut settings = Settings {
            model: "copilot:a".into(),
            ..Default::default()
        };
        settings
            .models
            .insert("local".into(), "ollama:qwen3-coder".into());
        settings.models.insert("bad".into(), "".into());
        settings
            .options
            .insert("openai:gpt-4.1".into(), Default::default());
        store.configure(&settings).unwrap();
        let mut b = Backend::open(store).unwrap();
        assert_eq!(
            b.models(),
            ["copilot:a", "copilot:b", "local", "openai:gpt-4.1"]
        );
        b.logout("chatgpt").unwrap();
        assert_eq!(b.target(), "copilot:a");
        b.logout("copilot").unwrap();
        assert!(!b.has_model());
        assert!(b.store.settings().unwrap().model.is_empty());
        assert_eq!(b.models(), ["local", "openai:gpt-4.1"]);
    }

    #[test]
    fn selective_undo_checks_order_and_preserves_unrelated_paths() {
        let temp = tempfile::tempdir().unwrap();
        let s = Store::new(temp.path().into(), temp.path().join("profile")).unwrap();
        let key = id();
        for (turn, path, before, after) in [
            ("t1", "first", "v1", "v2"),
            ("t2", "second", "a", "b"),
            ("t3", "first", "v2", "v3"),
        ] {
            s.record(
                &key,
                Change {
                    turn: turn.into(),
                    path: path.into(),
                    before: Some(before.into()),
                    after: after.into(),
                },
            )
            .unwrap();
            fs::write(temp.path().join(path), after).unwrap();
        }
        let list = s.changes(&key).unwrap();
        assert!(s.undo_at(&key, 0, &list[0], false).is_err());
        s.undo_at(&key, 1, &list[1], true).unwrap();
        assert_eq!(fs::read_to_string(temp.path().join("first")).unwrap(), "v3");
        assert_eq!(fs::read_to_string(temp.path().join("second")).unwrap(), "a");
        assert!(s.undo_at(&key, 1, &list[1], true).is_err());
        s.undo(&key, true).unwrap();
        s.undo_at(&key, 0, &list[0], false).unwrap();
        assert_eq!(fs::read_to_string(temp.path().join("first")).unwrap(), "v1");
    }
}
