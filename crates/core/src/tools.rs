use super::*;
use rig::{
    completion::ToolDefinition,
    tool::{ToolDyn, ToolError},
    wasm_compat::WasmBoxedFuture,
};
use tokio::sync::watch;
pub(super) struct Tool {
    pub def: ToolDefinition,
    pub turn: Turn,
    pub remote: Option<mcp::Remote>,
}
impl ToolDyn for Tool {
    fn name(&self) -> String {
        self.def.name.clone()
    }
    fn definition(&self, _: String) -> WasmBoxedFuture<'_, ToolDefinition> {
        Box::pin(async { self.def.clone() })
    }
    fn call(&self, args: String) -> WasmBoxedFuture<'_, Result<String, ToolError>> {
        Box::pin(async move {
            let t = &self.turn;
            let a: V = serde_json::from_str(&args).map_err(ToolError::JsonError)?;
            let summary = [
                "file_path",
                "path",
                "command",
                "query",
                "pattern",
                "name",
                "url",
                "message",
            ]
            .iter()
            .find_map(|k| a[k].as_str())
            .unwrap_or("");
            t.app.log("INFO", &format!("tool {}", self.def.name));
            let visible = !matches!(self.def.name.as_str(), "notify" | "ask_user");
            if visible {
                t.emit(Event::Tool(self.name(), clip(summary, 160)));
            }
            let operation = async {
                ensure!(!t.tx.is_closed(), "Cancelled");
                if let Some(remote) = &self.remote {
                    t.ask(format!("Call {}?\n{a}", self.name()), true).await?;
                    remote.invoke(a).await
                } else {
                    dispatch(t, &self.def.name, a).await
                }
            };
            let result = tokio::select! {
                biased;
                _=t.cancel.cancelled()=>return Ok("Cancelled".into()),
                result=operation=>result,
            };
            let out = match result {
                Ok(v) => clip(&v, 48000),
                Err(e) => format!("Error: {e:#}"),
            };
            if out.starts_with("Error:") {
                t.app
                    .log("ERROR", &format!("tool {} failed", self.def.name));
            }
            if visible {
                t.emit(Event::Result(self.name(), clip(&out, 4000)));
            }
            Ok(out)
        })
    }
}
// A trailing ? marks optional parameters. Keep schemas next to tool descriptions.
const SPECS: &[(&str, &str, &str)] = &[
    (
        "read_project_instructions",
        "Read applicable AGENTS.md files",
        "working_directory?",
    ),
    (
        "read_file",
        "Read numbered lines (one-based start/end or zero-based offset + limit). PDF pages example 1-4,7",
        "file_path start_line? end_line? offset? limit? pages?",
    ),
    (
        "outline_file",
        "Find declarations and signatures",
        "file_path max_depth?",
    ),
    (
        "write_file",
        "Create or replace a file after reading it",
        "file_path content",
    ),
    ("append_file", "Append to a file", "file_path content"),
    (
        "edit_file",
        "Replace one unique exact substring",
        "file_path old_string new_string preview?",
    ),
    ("list_directory", "List immediate children", "path?"),
    (
        "grep_search",
        "Search with a regex, respecting gitignore",
        "pattern path? glob? file_pattern? ignore_case? context?",
    ),
    (
        "glob_search",
        "List matching relative paths",
        "pattern path?",
    ),
    (
        "execute_shell",
        "Run a shell command. Timeout in seconds",
        "command input? pty? timeout?",
    ),
    (
        "bash_background",
        "Launch background job",
        "command name? input? pty?",
    ),
    ("bash_status", "Check job status", "job_id"),
    ("bash_output", "Read output tail", "job_id"),
    ("bash_wait", "Wait for exit or timeout", "job_id timeout?"),
    (
        "bash_input",
        "Write to stdin, include newline if needed",
        "job_id input",
    ),
    ("bash_kill", "Terminate job", "job_id"),
    (
        "todo_write",
        "Replace plan. Each item has content and status (pending, in_progress or completed)",
        "todos",
    ),
    (
        "todo_update",
        "Update one zero-based item by index or match",
        "index? match? content? status? active_form?",
    ),
    ("todo_read", "Read plan", ""),
    ("notify", "Send progress to user", "message"),
    ("ask_user", "Ask for input", "question"),
    (
        "remember",
        "Save durable memory",
        "text scope? kind? evidence? auto?",
    ),
    ("recall", "Search memories", "query?"),
    ("list_memories", "List memories", ""),
    ("forget", "Delete a memory", "id"),
    ("revise_memory", "Correct memory", "id text"),
    (
        "web_search",
        "Search public pages. Recency d/w/m/y, domain in site, fetch_top 0–3",
        "query site? recency? max_results? fetch_top?",
    ),
    ("web_read", "Read URL as Markdown", "url max_length?"),
    ("load_skill", "Load SKILL.md", "name"),
    ("load_agent", "Load agent definition", "name"),
    (
        "spawn_subagent",
        "Delegate to a configured agent. isolation may be worktree",
        "name task background? isolation?",
    ),
    ("subagent_status", "Inspect run", "id"),
    ("subagent_wait", "Wait for run", "id"),
    (
        "subagent_message",
        "Send follow-up instructions",
        "id message",
    ),
    ("subagent_stop", "Cancel run", "id"),
];
pub fn list(t: &Turn) -> Vec<Box<dyn ToolDyn>> {
    let mut tools: Vec<Box<dyn ToolDyn>> = vec![];
    for &(name, description, spec) in SPECS {
        if (t.child && name.contains("subagent"))
            || t.app.settings.disabled_tools.iter().any(|n| n == name)
        {
            continue;
        }
        let mut props = json!({});
        let mut required = vec![];
        for arg in spec.split_whitespace() {
            let k = arg.trim_end_matches('?');
            if !arg.ends_with('?') {
                required.push(k)
            }
            props[k] = match k {
                "todos" => {
                    json!({"type":"array","items":{"type":"object","properties":{"content":{"type":"string"},"active_form":{"type":"string"},"status":{"type":"string"}},"required":["content","status"]}})
                }
                "offset" | "limit" | "max_depth" | "context" | "timeout" | "index"
                | "max_results" | "fetch_top" | "max_length" | "start_line" | "end_line" => {
                    json!({"type":"integer"})
                }
                "ignore_case" | "auto" | "preview" | "pty" | "background" => {
                    json!({"type":"boolean"})
                }
                _ => json!({"type":"string"}),
            };
        }
        tools.push(Box::new(Tool {
            turn: t.clone(),
            remote: None,
            def: ToolDefinition {
                name: name.into(),
                description: description.into(),
                parameters: json!({"type":"object","properties":props,"required":required}),
            },
        }));
    }
    tools
}
fn arg<'a>(a: &'a V, k: &str) -> Result<&'a str> {
    a[k].as_str().with_context(|| format!("Missing {k}"))
}
fn files(t: &Turn, n: &str, a: &V) -> Result<String> {
    let s = &t.app.store;
    let path = s.path(
        ["file_path", "path", "working_directory"]
            .iter()
            .find_map(|k| a[k].as_str())
            .unwrap_or("."),
    )?;
    let mut out = String::new();
    match n {
        "read_project_instructions" => {
            let mut paths: Vec<_> = path
                .ancestors()
                .take_while(|p| p.starts_with(&s.root))
                .collect();
            paths.reverse();
            for dir in paths {
                let p = s.path(dir.join("AGENTS.md"))?;
                if p.is_file() {
                    out += &format!("{}\n{}\n", p.display(), fs::read_to_string(&p)?)
                }
            }
            if out.is_empty() {
                out = "No AGENTS.md found".into()
            }
        }
        "list_directory" => {
            for item in fs::read_dir(path)?.flatten() {
                out += &format!(
                    "{}{}\n",
                    item.file_name().to_string_lossy(),
                    if item.path().is_dir() { "/" } else { "" }
                )
            }
        }
        "grep_search" | "glob_search" => {
            let pattern = arg(a, "pattern")?;
            let grep = n == "grep_search";
            let re = if grep {
                Some(
                    regex::RegexBuilder::new(pattern)
                        .case_insensitive(a["ignore_case"] == true)
                        .build()?,
                )
            } else {
                None
            };
            let glob = globset::Glob::new(if grep {
                a["file_pattern"]
                    .as_str()
                    .or(a["glob"].as_str())
                    .unwrap_or("**")
            } else {
                pattern
            })?
            .compile_matcher();
            for entry in ignore::WalkBuilder::new(&path)
                .require_git(false)
                .build()
                .flatten()
            {
                let p = entry.path();
                if !p.is_file() || s.path(p).is_err() {
                    continue;
                }
                let rel = p.strip_prefix(&path).unwrap_or(p);
                if !glob.is_match(rel) && !glob.is_match(entry.file_name()) {
                    continue;
                }
                let display = p.strip_prefix(&s.root)?.display();
                if let Some(re) = &re {
                    if p.metadata()?.len() > 2_000_000 {
                        continue;
                    }
                    if let Ok(text) = fs::read_to_string(p) {
                        let lines = text.lines().collect::<Vec<_>>();
                        let ctx = a["context"].as_u64().unwrap_or(0).min(20) as usize;
                        let mut sent = 0;
                        for (i, line) in lines.iter().enumerate() {
                            if re.is_match(line) {
                                for (j, l) in lines
                                    .iter()
                                    .enumerate()
                                    .take(i + 1 + ctx)
                                    .skip(i.saturating_sub(ctx).max(sent))
                                {
                                    out += &format!("{display}:{}: {}\n", j + 1, clip(l, 500));
                                    sent = j + 1;
                                }
                                if out.len() > 48000 {
                                    break;
                                }
                            }
                        }
                    }
                } else {
                    out += &format!("{display}\n")
                }
                if out.len() > 48000 {
                    break;
                }
            }
        }
        "read_file" | "outline_file" => {
            ensure!(
                path.is_file() && path.metadata()?.len() <= 8_000_000,
                "Expected regular file under 8 MB"
            );
            if path.extension().is_some_and(|x| x == "pdf") {
                return outline::pdf(&path, a["pages"].as_str());
            }
            let text = fs::read_to_string(&path)?;
            if n == "outline_file" {
                return outline::outline(
                    &path,
                    &text,
                    a["max_depth"].as_u64().unwrap_or(2).min(30),
                );
            }
            let start = a["start_line"]
                .as_u64()
                .unwrap_or_else(|| a["offset"].as_u64().unwrap_or(0).saturating_add(1));
            let end = a["end_line"].as_u64().unwrap_or_else(|| {
                start
                    .saturating_add(a["limit"].as_u64().unwrap_or(u64::MAX))
                    .saturating_sub(1)
            });
            for (i, line) in text.lines().enumerate() {
                if (start..=end).contains(&(i as u64 + 1)) {
                    out += &format!("{:>4} │ {line}\n", i + 1);
                    if out.len() > 48000 {
                        break;
                    }
                }
            }
            if n == "read_file" {
                t.app.shared.reads.lock().unwrap().insert(path, text);
            }
        }
        _ => {
            let before = if path.try_exists()? {
                Some(fs::read_to_string(&path)?)
            } else {
                None
            };
            let old = before.as_deref().unwrap_or("");
            let mut reads = t.app.shared.reads.lock().unwrap();
            if before.is_some() {
                ensure!(
                    reads.get(&path) == before.as_ref(),
                    "Read the current file before editing"
                )
            }
            let after = match n {
                "write_file" => arg(a, "content")?.into(),
                "append_file" => format!("{old}{}", arg(a, "content")?),
                "edit_file" => {
                    let target = arg(a, "old_string")?;
                    ensure!(
                        !target.is_empty() && old.matches(target).count() == 1,
                        "Expected a unique exact match"
                    );
                    old.replacen(target, arg(a, "new_string")?, 1)
                }
                _ => bail!("Unknown tool {n}"),
            };
            let c = Change {
                turn: t.id.clone(),
                path: path.strip_prefix(&s.root)?.into(),
                before,
                after: after.clone(),
            };
            out = c.diff();
            if a["preview"] == true {
                return Ok(out);
            }
            fs::create_dir_all(path.parent().context("Missing parent")?)?;
            fs::write(&path, &after)?;
            reads.insert(path, after);
            s.record(&t.app.session, c)?;
        }
    }
    Ok(out)
}
async fn dispatch(t: &Turn, n: &str, a: V) -> Result<String> {
    let s = &t.app.store;
    match n {
        "notify" => {
            t.emit(Event::Notice(arg(&a, "message")?.into()));
            Ok("Sent".into())
        }
        "ask_user" => t.ask(arg(&a, "question")?.into(), false).await,
        "remember" | "forget" | "revise_memory" => s.memory(n, a),
        "recall" | "list_memories" => s.memories(a["query"].as_str().unwrap_or("")),
        "load_skill" | "load_agent" => {
            let kind = if n == "load_skill" {
                "skills"
            } else {
                "agents"
            };
            let entry = s
                .catalog(kind)
                .remove(arg(&a, "name")?)
                .context("Not found")?;
            Ok(format!("{}\n{}", entry.path.display(), entry.text))
        }
        "web_read" | "web_search" => web::run(n, &a).await,
        n if n.starts_with("bash_") || n == "execute_shell" => jobs::execute(t, n, &a).await,
        n if n.contains("subagent") => delegate(t, n, &a).await,
        n if n.starts_with("todo_") => {
            let path = s.workspace.join(format!("{}-todos.json", t.app.session));
            let mut list: Vec<V> = read(&path)?;
            if n == "todo_write" {
                list = serde_json::from_value(a["todos"].clone())?
            }
            if n == "todo_update" {
                let i = a["index"]
                    .as_u64()
                    .map(|x| x as usize)
                    .or_else(|| list.iter().position(|v| v["content"] == a["match"]))
                    .context("No matching task")?;
                if a["status"] == "in_progress" {
                    for old in &mut list {
                        if old["status"] == "in_progress" {
                            old["status"] = json!("pending")
                        }
                    }
                }
                let item = list.get_mut(i).context("No such task")?;
                for k in ["content", "status", "active_form"] {
                    if a[k].is_string() {
                        item[k] = a[k].clone()
                    }
                }
            }
            if n != "todo_read" {
                ensure!(
                    list.iter().filter(|v| v["status"] == "in_progress").count() <= 1,
                    "Only one task can be in progress"
                );
                ensure!(
                    list.iter().all(|v| matches!(
                        v["status"].as_str(),
                        Some("pending" | "in_progress" | "completed")
                    )),
                    "Invalid task status"
                );
                write(&path, &list)?
            }
            Ok(serde_json::to_string_pretty(&list)?)
        }
        _ => files(t, n, &a),
    }
}
pub struct Run {
    pub title: String,
    pub state: watch::Receiver<String>,
    steer: mpsc::UnboundedSender<String>,
    pub abort: tokio::task::AbortHandle,
}
/// Overlay the working tree without staging or committing anything in the parent.
async fn snapshot(source: &Store, target: &Store) -> Result<()> {
    for args in [
        vec![
            "diff",
            "--no-renames",
            "--name-only",
            "-z",
            "HEAD",
            "--",
            ".",
        ],
        vec![
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
    ] {
        let result = tokio::process::Command::new("git")
            .args(args)
            .current_dir(&source.root)
            .output()
            .await?;
        ensure!(result.status.success(), "Unable to enumerate local changes");
        for rel in result.stdout.split(|b| *b == 0).filter(|b| !b.is_empty()) {
            let name = std::str::from_utf8(rel)?;
            let Ok(src) = source.path(name) else { continue };
            let dst = target.path(name)?;
            if src.is_file() {
                fs::create_dir_all(dst.parent().context("Missing worktree directory")?)?;
                fs::copy(src, dst)?;
            } else if !src.exists() && dst.is_file() {
                fs::remove_file(dst)?;
            }
        }
    }
    Ok(())
}

async fn delegate(t: &Turn, n: &str, a: &V) -> Result<String> {
    let runs = &t.app.shared.runs;
    let key = if n == "spawn_subagent" {
        let name = arg(a, "name")?;
        let entry = t
            .app
            .store
            .catalog("agents")
            .remove(name)
            .context("Unknown agent")?;
        t.emit(Event::Notice(format!("Starting {name}")));
        let mut child = t.clone();
        child.child = true;
        child.cancel = Default::default();
        child.app.session = id();
        child.id = id();
        let key = child.app.session.clone();
        let mut task = arg(a, "task")?.to_string();
        let title = format!("{name} · {task}");
        if let Some(model) = entry.meta["model"].as_str() {
            child.app.model = model.into()
        }
        let allow = entry
            .meta
            .get("tools")
            .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
            .transpose()?;
        if a["isolation"] == "worktree" {
            let prefix = tokio::process::Command::new("git")
                .args(["rev-parse", "--show-prefix"])
                .current_dir(&t.app.store.root)
                .output()
                .await?;
            ensure!(
                prefix.status.success() && prefix.stdout.iter().all(u8::is_ascii_whitespace),
                "Worktree isolation needs a Git repository root"
            );
            let dir = t.app.store.home.join("trees").join(&key);
            fs::create_dir_all(dir.parent().unwrap())?;
            let result = tokio::process::Command::new("git")
                .current_dir(&t.app.store.root)
                .args(["worktree", "add", "--detach"])
                .arg(&dir)
                .arg("HEAD")
                .output()
                .await?;
            ensure!(result.status.success(), "Git worktree creation failed");
            child.app.store = Store::new(dir, t.app.store.home.clone())?;
            snapshot(&t.app.store, &child.app.store).await?;
        }
        child.app.shared = Default::default();
        let (send, state) = watch::channel("running".to_string());
        let (steer, mut inbox) = mpsc::unbounded_channel();
        let prompt = format!(
            "{}\nSpecialist instructions\n{}",
            child.prompt(),
            entry.text
        );
        let handle = tokio::spawn(async move {
            let _cancel_on_drop = child.cancel.clone().drop_guard();
            let mut history = vec![];
            loop {
                let result = child
                    .run(
                        &mut history,
                        Message::user(task),
                        prompt.clone(),
                        allow.clone(),
                    )
                    .await;
                if let Ok(next) = inbox.try_recv() {
                    task = next;
                    continue;
                }
                let summary = result.unwrap_or_else(|e| format!("Failed: {e:#}"));
                let changes = child
                    .app
                    .store
                    .changes(&child.app.session)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| c.path.display().to_string())
                    .collect::<Vec<_>>();
                child.emit(Event::Notice(format!(
                    "Agent {} finished",
                    child.app.session
                )));
                let _ = send.send(format!(
                    "{summary}\nWorkspace {} · changes {changes:?}",
                    child.app.store.root.display()
                ));
                break;
            }
        });
        runs.lock().unwrap().insert(
            key.clone(),
            Run {
                title,
                state,
                steer,
                abort: handle.abort_handle(),
            },
        );
        if a["background"] == true {
            return Ok(format!("id: {key}"));
        }
        key
    } else {
        arg(a, "id")?.into()
    };
    let mut state = {
        let map = runs.lock().unwrap();
        let run = map.get(&key).context("Unknown agent")?;
        if n == "subagent_stop" {
            run.abort.abort();
            return Ok("Stopped".into());
        }
        if n == "subagent_message" {
            run.steer.send(arg(a, "message")?.into())?;
            return Ok("Queued".into());
        }
        run.state.clone()
    };
    if n != "subagent_status" && *state.borrow() == "running" {
        state.changed().await.context("Agent stopped")?;
    }
    Ok(state.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Turn) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().into(), tmp.path().join("state")).unwrap();
        let (tx, _) = channel();
        (
            tmp,
            Turn {
                app: Backend::open(store).unwrap(),
                tx,
                id: id(),
                child: false,
                cancel: Default::default(),
            },
        )
    }
    #[test]
    fn stale_reads_and_ambiguous_edits_are_rejected() {
        let (_dir, t) = fixture();
        let s = &t.app.store;
        let path = s.root.join("demo");
        fs::write(&path, "a a").unwrap();
        let args = json!({"file_path":"demo","old_string":"a","new_string":"b"});
        assert!(files(&t, "edit_file", &args).is_err());
        files(&t, "read_file", &args).unwrap();
        assert!(files(&t, "edit_file", &args).is_err());
        fs::write(&path, "a").unwrap();
        assert!(files(&t, "edit_file", &args).is_err());
        files(&t, "read_file", &args).unwrap();
        files(&t, "edit_file", &args).unwrap();
        fs::write(&path, "manual edit").unwrap();
        assert!(s.undo(&t.app.session, false).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "manual edit");
    }
    #[test]
    fn traversal_and_private_state_are_denied() {
        let (_dir, t) = fixture();
        let s = &t.app.store;
        for path in ["../outside", ".git/config", ".env", "state/config.json"] {
            assert!(s.path(path).is_err(), "{path}")
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&s.home, s.root.join("link")).unwrap();
            assert!(s.path("link/file").is_err());
        }
    }
    #[tokio::test]
    async fn approval_denial_prevents_execution() {
        let (_dir, mut t) = fixture();
        let (tx, mut rx) = channel();
        t.tx = tx;
        let future = dispatch(
            &t,
            "execute_shell",
            json!({"command":"echo unexpected > demo"}),
        );
        let (result, _) = tokio::join!(future, async {
            let Some(Event::Question {
                approval, reply, ..
            }) = rx.recv().await
            else {
                panic!()
            };
            assert!(approval);
            reply.send("no".into()).unwrap();
        });
        assert!(result.is_err());
        assert!(!t.app.store.root.join("demo").exists());
    }
    #[tokio::test]
    async fn background_job_captures_output() {
        let (_dir, mut t) = fixture();
        t.app.yolo = true;
        let task = dispatch(&t, "bash_background", json!({"command":"echo output-ok"}))
            .await
            .unwrap();
        let result = dispatch(
            &t,
            "bash_wait",
            json!({"job_id":task.strip_prefix("job_id: ").unwrap(),"timeout":5}),
        )
        .await
        .unwrap();
        assert!(result.contains("exit 0"));
        assert!(result.matches("output-ok").count() >= 2)
    }
    #[test]
    fn memory_scope_and_updates() {
        let (_dir, t) = fixture();
        let s = &t.app.store;
        let key = s.memory("remember", json!({"text":"first"})).unwrap();
        s.memory("revise_memory", json!({"id":key,"text":"second"}))
            .unwrap();
        assert!(s.memories("second").unwrap().contains(&key));
        s.memory("forget", json!({"id":key})).unwrap();
        assert_eq!(s.memories("").unwrap(), "");
    }
    #[test]
    fn import_preserves_prose_only() {
        let (_dir, t) = fixture();
        let s = &t.app.store;
        let p = s.root.join("sample.jsonl");
        fs::write(&p,json!({"type":"user","message":{"content":[{"type":"text","text":"request"},{"type":"tool_result","content":"hidden"}]}}).to_string()).unwrap();
        let session = s.import("claude", p.to_str().unwrap()).unwrap();
        assert_eq!(session.transcript, vec![("You".into(), "request".into())]);
    }
}
