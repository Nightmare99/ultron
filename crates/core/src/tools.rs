use super::*;
use rig::{
    completion::ToolDefinition,
    tool::{ToolDyn, ToolError},
    wasm_compat::WasmBoxedFuture,
};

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
            let active = self.turn.active();
            let t = active.as_ref();
            let a: V = serde_json::from_str(&args).map_err(ToolError::JsonError)?;
            let remember = self.def.name == "remember";
            let scope = if a["scope"] == "global" {
                "global"
            } else {
                "workspace"
            };
            let summary = if remember {
                memory_title(&a)
            } else {
                let value = [
                    "file_path",
                    "path",
                    "command",
                    "query",
                    "pattern",
                    "name",
                    "url",
                    "message",
                    "id",
                    "memory_id",
                    "agent_name",
                    "job_id",
                    "tags",
                ]
                .iter()
                .find_map(|k| a[k].as_str())
                .unwrap_or("");
                clip(value, 160)
            };
            let tool = logging::identifier(&self.def.name);
            let started = std::time::Instant::now();
            t.log(
                "INFO",
                &format!("tool.start name={tool} remote={}", self.remote.is_some()),
            );
            let visible = !matches!(self.def.name.as_str(), "notify" | "ask_user");
            let command = (self.def.name == "execute_shell" && self.remote.is_none())
                .then(|| a["command"].as_str())
                .flatten();
            if visible {
                t.emit(Event::Tool(
                    self.name(),
                    command.unwrap_or(&summary).to_owned(),
                ));
            }
            if visible && let Some(p) = &t.progress {
                p.lock().unwrap().current_tool =
                    Some(format!("{} {}", self.name(), summary).trim_end().to_owned());
            }
            let prefix = command.map(|cmd| jobs::report_prefix(a["name"].as_str().unwrap_or(cmd)));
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
            let reported = result.is_ok()
                && self.remote.is_none()
                && matches!(
                    self.def.name.as_str(),
                    "read_file"
                        | "write_file"
                        | "edit_file"
                        | "append_file"
                        | "load_skill"
                        | "load_agent"
                );
            let failure = result.as_ref().err().map(logging::failure);
            let report = result.unwrap_or_else(|e| format!("Error: {e:#}"));
            let out = clip(&report, 48000);
            let failed = out.starts_with("Error:")
                || prefix.as_deref().is_some_and(|label| {
                    !out.starts_with("Promoted to background after ")
                        && !out
                            .strip_prefix(label)
                            .is_some_and(|body| body.starts_with("exit 0\n"))
                });
            let status = if failed {
                failure.unwrap_or("failed")
            } else {
                "ok"
            };
            t.log(if failed {"WARNING"} else {"INFO"}, &format!("tool.finish name={tool} status={status} elapsed_ms={} result_bytes={} truncated={}",started.elapsed().as_millis(),report.len(),out!=report));
            if let Some(p) = &t.progress {
                p.lock().unwrap().record(&self.def.name, &summary, &out);
            }
            if visible && !reported {
                // Keep the raw memory ID in the model's tool result for later revisions.
                let display = if let Some(prefix) = prefix {
                    // Keep the entire captured report for F3. The command has
                    // its own event and may itself span several lines.
                    report.strip_prefix(&prefix).unwrap_or(&report).to_owned()
                } else if remember && !out.starts_with("Error:") {
                    format!("Saved to {scope} memory · {out}")
                } else {
                    clip(&out, 4000)
                };
                t.emit(Event::Result(self.name(), display));
            }
            Ok(out)
        })
    }
}
// A trailing ? marks optional parameters. Keep schemas next to tool descriptions.
pub(super) const SPECS: &[(&str, &str, &str)] = &[
    (
        "read_file",
        "Read numbered lines (one-based start/end or zero-based offset + limit). PDF pages example 1-4,7. For visual PDF previews use include_images with up to four pages. Read a PNG, JPEG, GIF, BMP or WebP image to inspect it visually",
        "file_path start_line? end_line? offset? limit? pages? include_images?",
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
        "Run a shell command. Timeout in seconds. Long commands may return a running background job ID. Follow it with bash_status, bash_output or bash_wait instead of restarting it.",
        "command input? pty? timeout?",
    ),
    (
        "bash_background",
        "Launch background job",
        "command name? input? pty? timeout?",
    ),
    ("bash_status", "Check one job or list all jobs", "job_id?"),
    (
        "bash_output",
        "Read the last N lines or poll from a prior next_byte offset",
        "job_id tail? since_byte?",
    ),
    ("bash_wait", "Wait for exit or timeout", "job_id timeout?"),
    (
        "bash_input",
        "Write input to stdin. Optional end is appended verbatim",
        "job_id input end?",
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
    (
        "notify",
        "Send a concise Markdown update without emoji. Optional level (info, success, warning or error) and short title.",
        "message level? title?",
    ),
    (
        "ask_user",
        "Ask for input with 2–10 choices, or a free-form answer",
        "question options? multi_select? allow_other? allow_cancel?",
    ),
    (
        "remember",
        "Save durable memory. Supply a short descriptive title and the full text.",
        "text title? tags? scope? kind? evidence? auto?",
    ),
    (
        "recall",
        "Match keywords in memory titles, text and tags. Optional comma-separated tags match any. Defaults to 5 results.",
        "query? tags? n_results?",
    ),
    (
        "list_memories",
        "List newest memories first (default 20)",
        "limit?",
    ),
    ("forget", "Delete a memory", "id"),
    ("revise_memory", "Correct memory", "id text evidence?"),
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
        "name task background? isolation? timeout_seconds? max_tokens?",
    ),
    ("subagent_status", "Inspect one or all tasks", "task_id?"),
    (
        "subagent_wait",
        "Wait up to 60 seconds for progress",
        "task_id timeout_seconds?",
    ),
    (
        "subagent_message",
        "Send follow-up instructions",
        "task_id message",
    ),
    ("subagent_stop", "Cancel run", "task_id"),
];
pub fn list(t: &Turn) -> Vec<Box<dyn ToolDyn>> {
    let mut tools: Vec<Box<dyn ToolDyn>> = vec![];
    for &(name, description, spec) in SPECS {
        if (t.progress.is_some() && (name.contains("subagent") || name.starts_with("bash_")))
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
                "timeout" => json!({"type":"number"}),
                "level" => json!({"type":"string","enum":["info","success","warning","error"]}),
                "options" => json!({"type":"array","items":{"type":"string"}}),
                "multi_select" | "allow_other" | "allow_cancel" => json!({"type":"boolean"}),
                "todos" => {
                    json!({"type":"array","items":{"type":"object","properties":{"content":{"type":"string"},"active_form":{"type":"string"},"status":{"type":"string"}},"required":["content","status"]}})
                }
                "tail" | "since_byte" | "n_results" | "timeout_seconds" | "max_tokens"
                | "offset" | "limit" | "max_depth" | "context" | "index" | "max_results"
                | "fetch_top" | "max_length" | "start_line" | "end_line" => {
                    json!({"type":"integer"})
                }
                "include_images" | "ignore_case" | "auto" | "preview" | "pty" | "background" => {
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
pub(super) fn arg<'a>(a: &'a V, k: &str) -> Result<&'a str> {
    a[k].as_str().with_context(|| format!("Missing {k}"))
}
async fn files(t: &Turn, n: &str, a: &V) -> Result<String> {
    let s = &t.app.store;
    let requested = match n {
        "list_directory" | "glob_search" | "grep_search" => a["path"].as_str().unwrap_or("."),
        "read_file" | "outline_file" | "write_file" | "edit_file" | "append_file" => {
            arg(a, "file_path")?
        }
        _ => bail!("Unknown tool {n}"),
    };
    let path = t
        .file_target(n, Path::new(requested), a["preview"] == true)
        .await?;
    let external = !path.starts_with(&s.root);
    if !external {
        let dir = if path.is_dir() {
            path.as_path()
        } else {
            path.parent().unwrap_or(&s.root)
        };
        t.enter_directory(
            dir,
            matches!(n, "edit_file" | "write_file" | "append_file") && a["preview"] != true,
        )?;
    }
    let mut out = String::new();
    match n {
        "list_directory" => {
            for (i, item) in fs::read_dir(path)?.flatten().enumerate() {
                if i % 256 == 0 {
                    tokio::task::yield_now().await;
                }
                out += &format!(
                    "{}{}\n",
                    item.file_name().to_string_lossy(),
                    if item.file_type()?.is_dir() { "/" } else { "" }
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
            let scope = s.clone();
            let mut walker = ignore::WalkBuilder::new(&path);
            walker
                .require_git(false)
                .follow_links(false)
                .parents(!external)
                .filter_entry(move |entry| {
                    !entry.path_is_symlink() && scope.check_protected(entry.path()).is_ok()
                });
            for (i, entry) in walker.build().flatten().enumerate() {
                if i % 64 == 0 {
                    tokio::task::yield_now().await;
                }
                let p = entry.path();
                if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    continue;
                }
                let rel = p.strip_prefix(&path).unwrap_or(p);
                if !glob.is_match(rel) && !glob.is_match(entry.file_name()) {
                    continue;
                }
                if !s
                    .resolve_path(p)
                    .is_ok_and(|resolved| resolved == p && resolved.starts_with(&path))
                {
                    continue;
                }
                let display = p.strip_prefix(&s.root).unwrap_or(p).display();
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
            if n == "read_file"
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
                        )
                    })
            {
                let label = t.attach(&fs::read(&path)?)?;
                let message = format!("{} · {label}", path.display());
                t.emit(Event::Result(n.into(), clip(&message, 4000)));
                return Ok(message);
            }
            if path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
            {
                let bytes = fs::read(&path)?;
                let selection = a["pages"].as_str().map(str::to_owned);
                let images = n == "read_file" && a["include_images"] == true;
                let cancel = t.cancel.clone();
                let (text, previews) = tokio::task::spawn_blocking(move || {
                    outline::pdf(bytes, selection.as_deref(), images, &cancel)
                })
                .await
                .context("PDF reader failed")??;
                let mut pending = t.images.lock().unwrap();
                ensure!(
                    pending.len() + previews.len() <= 4,
                    "Read additional images on the next round"
                );
                pending.extend(previews);
                if n == "read_file" {
                    t.emit(Event::Result(n.into(), clip(&text, 4000)));
                }
                return Ok(text);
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
                // Count numbered source rows before the shorter activity preview.
                // Keep the original numbered text unchanged for the model.
                let count = out.lines().count();
                let unit = if count == 1 { "line" } else { "lines" };
                let suffix = if out.len() > 48000 {
                    " · truncated"
                } else {
                    ""
                };
                t.emit(Event::Result(
                    n.into(),
                    format!("Read {count} {unit}{suffix}\n{}", clip(&out, 4000)),
                ));
            }
        }
        _ => {
            let before = if path.try_exists()? {
                ensure!(path.is_file(), "Expected a regular file");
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
                path: path.strip_prefix(&s.root).unwrap_or(&path).into(),
                before,
                after: after.clone(),
            };
            let (raw, update) = c.report(n, a["preview"] == true);
            out = raw;
            if !update.preview {
                ensure!(!t.cancel.is_cancelled(), "Interrupted");
                fs::create_dir_all(path.parent().context("Missing parent")?)?;
                fs::write(&path, &after)?;
                reads.insert(path, after);
                s.record(&t.app.session, c)?;
            }
            t.emit(Event::FileChange(update));
        }
    }
    Ok(out)
}
// Remove whole graphemes so joined emoji, flags and keycaps leave no residue.
// Bare digits, # and * are valid text even though Unicode marks them Emoji.
fn notification_text(message: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    static PICTOGRAPH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"[\p{Extended_Pictographic}\p{Emoji_Presentation}\p{Emoji_Modifier}\x{20E3}]",
        )
        .unwrap()
    });
    let mut clean = String::with_capacity(message.len());
    let mut removed = false;
    for cluster in message.graphemes(true) {
        if PICTOGRAPH.is_match(cluster) && !matches!(cluster, "©" | "®" | "™") {
            removed = true;
            continue;
        }
        if removed
            && clean.ends_with(' ')
            && (cluster == " " || matches!(cluster, "." | "," | "!" | "?" | ":" | ";"))
        {
            clean.pop();
        }
        clean.push_str(cluster);
        removed = false;
    }
    clean.trim().to_owned()
}

async fn dispatch(t: &Turn, n: &str, a: V) -> Result<String> {
    let s = &t.app.store;
    match n {
        "notify" => {
            let message = notification_text(arg(&a, "message")?);
            ensure!(!message.is_empty(), "Provide a text update without emoji");
            let level = match a["level"].as_str().or_else(|| a["severity"].as_str()) {
                Some("success") => Level::Success,
                Some("warning" | "warn") => Level::Warning,
                Some("error") => Level::Error,
                _ => Level::Info,
            };
            let title =
                notification_text(a["title"].as_str().unwrap_or("")).replace(['\n', '\r'], " ");
            let body = if title.is_empty() {
                message
            } else {
                format!("**{title}**\n\n{message}")
            };
            t.emit(Event::Notification(level, body));
            Ok("Sent".into())
        }
        "ask_user" => {
            let prompt = arg(&a, "question")?.to_owned();
            if a["options"].is_null() {
                return t.ask(prompt, false).await;
            }
            let options: Vec<String> = serde_json::from_value(a["options"].clone())?;
            ensure!(
                (2..=10).contains(&options.len())
                    && options
                        .iter()
                        .all(|x| !x.trim().is_empty() && !x.contains(['\r', '\n'])),
                "Supply 2–10 nonempty one-line choices"
            );
            let choices = Choices {
                options,
                multi_select: a["multi_select"] == true,
                allow_other: a["allow_other"] != false,
                allow_cancel: a["allow_cancel"] != false,
            };
            let answer = t.question(prompt, false, Some(choices)).await?;
            Ok(if answer.is_empty() {
                "Cancelled".into()
            } else {
                answer
            })
        }
        "remember" | "forget" | "revise_memory" => s.memory(n, a),
        "recall" | "list_memories" => {
            let query = a["query"].as_str().unwrap_or("");
            let tags = a["tags"].as_str().unwrap_or_default();
            let limit = if n == "recall" {
                a["n_results"].as_u64().unwrap_or(5)
            } else {
                a["limit"].as_u64().unwrap_or(20)
            };
            let found = s.find_memories(query, tags, limit as usize)?;
            Ok(if !found.is_empty() {
                found
            } else if query.trim().is_empty() && tags.trim().is_empty() {
                "No saved memories".into()
            } else {
                "No matching memories".into()
            })
        }
        "load_skill" | "load_agent" => {
            let kind = if n == "load_skill" {
                "skills"
            } else {
                "agents"
            };
            let entry = s.entry(kind, arg(&a, "name")?)?;
            let origin = format!("{} · {}", entry.source, entry.path.display());
            let description = entry
                .description()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            // Keep the full front matter for the model. Only the description
            // and Markdown instructions belong in the activity view.
            t.emit(Event::Result(
                n.to_owned(),
                clip(
                    &format!("{origin}\n{description}\n\n{}", entry.text),
                    48_000,
                ),
            ));
            Ok(format!("{origin}\n{}\n{}", entry.meta, entry.text))
        }
        "web_read" | "web_search" => web::run(n, &a).await,
        n if n.starts_with("bash_") || n == "execute_shell" => jobs::execute(t, n, &a).await,
        n if n.contains("subagent") => agents::delegate(t, n, &a).await,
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
        _ => files(t, n, &a).await,
    }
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
                progress: None,
                recording: Default::default(),
                checkpoint: Default::default(),
                evidence: Default::default(),
                images: Default::default(),
                guidance: Default::default(),
                cancel: Default::default(),
            },
        )
    }
    #[tokio::test]
    async fn extension_metadata_only_goes_to_the_model() {
        let (_dir, mut t) = fixture();
        let (tx, mut rx) = channel();
        t.tx = tx;
        for (tool, name) in [("load_skill", "skill-creation"), ("load_agent", "reviewer")] {
            let load = list(&t).into_iter().find(|x| x.name() == tool).unwrap();
            let raw = load.call(json!({"name":name}).to_string()).await.unwrap();
            let meta: V = serde_json::from_str(raw.lines().nth(1).unwrap()).unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::Tool(n, arg)) if n == tool && arg == name));
            let Event::Result(n, display) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(n, tool);
            assert_eq!(display.lines().nth(1).unwrap(), meta["description"]);
            assert!(display.ends_with(raw.splitn(3, '\n').nth(2).unwrap()));
            assert!(!display.contains("\"description\":"));
            assert!(rx.try_recv().is_err());
        }
    }
    #[test]
    fn guidance_obeys_directory_scope_and_protects_first_writes() {
        let (_dir, t) = fixture();
        let root = &t.app.store.root;
        let child = root.join("src");
        fs::create_dir(&child).unwrap();
        fs::write(root.join("AGENTS.md"), "default root").unwrap();
        fs::write(root.join("AGENTS.override.md"), "custom root").unwrap();
        fs::write(child.join("AGENTS.md"), "nested guidance").unwrap();
        t.enter_directory(root, false).unwrap();
        let guide = t.guidance.lock().unwrap().render();
        assert!(
            guide.contains("custom root")
                && !guide.contains("default root")
                && !guide.contains("nested guidance")
        );
        assert!(t.enter_directory(&child, true).is_err());
        let guide = t.guidance.lock().unwrap().render();
        assert!(guide.find("custom root").unwrap() < guide.find("nested guidance").unwrap());
        t.enter_directory(&child, true).unwrap();
        assert_eq!(t.guidance.lock().unwrap().render(), guide);
        assert!(!builtin_tools().any(|n| n == "read_project_instructions"));
    }
    #[tokio::test]
    async fn nested_mixed_case_guidance_is_indexed_and_scoped_on_access() {
        let (_dir, t) = fixture();
        let root = &t.app.store.root;
        let child = root.join("packages/api/src");
        fs::create_dir_all(&child).unwrap();
        fs::write(root.join("Agents.MD"), "Root rule").unwrap();
        fs::write(t.app.store.home.join("agents.md"), "Personal rule").unwrap();
        fs::write(root.join("packages/AgEnTs.md"), "Package rule").unwrap();
        fs::write(root.join("packages/api/agents.md"), "Ignored default").unwrap();
        fs::write(root.join("packages/api/agents.OVERRIDE.Md"), "API rule").unwrap();
        fs::write(child.join("file.txt"), "Hello").unwrap();
        t.start_guidance().await;
        let first = t.guidance.lock().unwrap().render();
        assert!(
            first.contains("Personal rule")
                && first.contains("Root rule")
                && first.contains("packages")
        );
        assert!(!first.contains("API rule"));
        assert!(
            dispatch(
                &t,
                "write_file",
                json!({"file_path":"packages/api/src/new","content":"denied"})
            )
            .await
            .is_err()
        );
        assert!(!child.join("new").exists());
        dispatch(
            &t,
            "read_file",
            json!({"file_path":"packages/api/src/file.txt"}),
        )
        .await
        .unwrap();
        let scoped = t.guidance.lock().unwrap().render();
        assert!(!scoped.contains("Ignored default"));
        assert!(scoped.find("Root rule").unwrap() < scoped.find("Package rule").unwrap());
        assert!(scoped.find("Package rule").unwrap() < scoped.find("API rule").unwrap());
        dispatch(
            &t,
            "write_file",
            json!({"file_path":"packages/api/src/new","content":"ok"}),
        )
        .await
        .unwrap();
    }
    #[test]
    fn notification_preserves_markdown_numbers_and_non_latin_text() {
        assert_eq!(
            notification_text("👩🏽‍💻 **Build #42** 🇯🇵 passed ⚠️.\n测试 1️⃣ complete"),
            "**Build #42** passed.\n测试 complete"
        );
        assert_eq!(notification_text("🚀✅"), "");
        assert_eq!(
            notification_text("Fix \x60a * b\x60 © 2026"),
            "Fix \x60a * b\x60 © 2026"
        );
    }
    #[tokio::test]
    async fn notify_emits_only_one_notice() {
        let (_dir, mut turn) = fixture();
        let (tx, mut rx) = channel();
        turn.tx = tx;
        let tool = list(&turn)
            .into_iter()
            .find(|t| t.name() == "notify")
            .unwrap();
        let result = tool
            .call(json!({"message":"✅ Ready 🚀"}).to_string())
            .await
            .unwrap();
        assert_eq!(result, "Sent");
        assert!(matches!(rx.try_recv(),Ok(Event::Notification(Level::Info,s)) if s=="Ready"));
        tool.call(json!({"level":"warning","title":"⚠️ Check","message":"**Failed**"}).to_string())
            .await
            .unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Event::Notification(Level::Warning,s)) if s=="**Check**\n\n**Failed**")
        );
        assert!(rx.try_recv().is_err());
    }
    #[tokio::test]
    async fn stale_reads_and_ambiguous_edits_are_rejected() {
        let (_dir, t) = fixture();
        let s = &t.app.store;
        let path = s.root.join("demo");
        fs::write(&path, "a a").unwrap();
        let args = json!({"file_path":"demo","old_string":"a","new_string":"b"});
        assert!(files(&t, "edit_file", &args).await.is_err());
        files(&t, "read_file", &args).await.unwrap();
        assert!(files(&t, "edit_file", &args).await.is_err());
        fs::write(&path, "a").unwrap();
        assert!(files(&t, "edit_file", &args).await.is_err());
        files(&t, "read_file", &args).await.unwrap();
        files(&t, "edit_file", &args).await.unwrap();
        fs::write(&path, "manual edit").unwrap();
        assert!(s.undo(&t.app.session, false).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "manual edit");
    }
    async fn decide(
        t: &mut Turn,
        tool: &str,
        args: V,
        answer: &str,
        description: &str,
    ) -> Result<String> {
        let (tx, mut rx) = channel();
        t.tx = tx;
        let (result, _) = tokio::join!(dispatch(t, tool, args), async {
            let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap();
            let Some(Event::Question {
                approval: true,
                choices: None,
                prompt,
                reply,
            }) = event
            else {
                panic!("missing approval")
            };
            assert!(
                prompt.contains("outside the workspace") && prompt.contains(description),
                "{prompt}"
            );
            reply.send(answer.into()).unwrap();
        });
        if result.is_ok() && matches!(tool, "write_file" | "edit_file" | "append_file") {
            assert!(matches!(rx.try_recv(), Ok(Event::FileChange(_))));
        } else if result.is_ok() && tool == "read_file" {
            assert!(matches!(rx.try_recv(), Ok(Event::Result(n, _)) if n == "read_file"));
        }
        assert!(rx.try_recv().is_err());
        result
    }

    #[tokio::test]
    async fn external_access_is_once_per_operation_and_independent_of_shell_approval() {
        let (_dir, mut t) = fixture();
        let other = tempfile::tempdir().unwrap();
        let file = other.path().join("nested").join("notes.txt");
        t.app
            .shared
            .approved_shell
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let args = json!({"file_path":file,"content":"first"});
        for answer in ["", "no"] {
            assert!(
                decide(&mut t, "write_file", args.clone(), answer, "notes.txt")
                    .await
                    .is_err()
            );
            assert!(!file.parent().unwrap().exists());
        }
        decide(&mut t, "write_file", args, "y", "Create or replace file")
            .await
            .unwrap();
        let read = json!({"file_path":file});
        assert!(
            decide(&mut t, "read_file", read.clone(), "no", "Read file")
                .await
                .is_err()
        );
        assert!(
            decide(&mut t, "read_file", read, "yes", "notes.txt")
                .await
                .unwrap()
                .contains("first")
        );
        let edit = json!({"file_path":file,"old_string":"first","new_string":"second"});
        assert!(
            decide(&mut t, "edit_file", edit.clone(), "", "Edit file")
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "first");
        decide(&mut t, "edit_file", edit, "yes", "Edit file")
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "second");
        let s = &t.app.store;
        let changes = s.changes(&t.app.session).unwrap();
        assert_eq!(changes[0].path, file.canonicalize().unwrap());
        s.undo(&t.app.session, true).unwrap();
        assert!(!file.exists());
    }

    #[tokio::test]
    async fn relative_parent_search_is_scoped_and_inside_paths_are_prompt_free() {
        let (_dir, mut t) = fixture();
        let original = t.app.store.root.clone();
        fs::create_dir(original.join("project")).unwrap();
        fs::create_dir(original.join("other")).unwrap();
        fs::write(original.join("other/demo.rs"), "fn found() {}").unwrap();
        fs::write(original.join("other/AGENTS.md"), "local guidance").unwrap();
        fs::write(original.join("AGENTS.md"), "unrelated guidance").unwrap();
        fs::write(original.join("other/id_rsa"), "found").unwrap();
        t.app.store = Store::new(original.join("project"), t.app.store.home.clone()).unwrap();
        let grep = decide(
            &mut t,
            "grep_search",
            json!({"path":"../other","pattern":"found"}),
            "y",
            "recursively",
        )
        .await
        .unwrap();
        assert!(grep.contains("demo.rs") && !grep.contains("id_rsa"));
        let glob = decide(
            &mut t,
            "glob_search",
            json!({"path":"../other","pattern":"*.rs"}),
            "y",
            "recursively",
        )
        .await
        .unwrap();
        assert!(glob.contains("demo.rs"));
        assert!(t.guidance.lock().unwrap().render().is_empty());
        dispatch(
            &t,
            "write_file",
            json!({"file_path":"../project/local.txt","content":"test"}),
        )
        .await
        .unwrap();
        assert!(
            dispatch(&t, "read_file", json!({"file_path":"local.txt"}))
                .await
                .unwrap()
                .contains("test")
        );
    }

    #[tokio::test]
    async fn yolo_allows_external_files_and_retains_read_and_private_path_checks() {
        let (_dir, mut t) = fixture();
        t.app.yolo = true;
        #[cfg(unix)]
        let other = tempfile::tempdir_in("/tmp").unwrap();
        #[cfg(not(unix))]
        let other = tempfile::tempdir().unwrap();
        let file = other.path().join("ultron.py");
        fs::write(&file, "def demo(): pass").unwrap();
        let args = json!({"file_path":file,"content":"\n# changed"});
        assert!(dispatch(&t, "append_file", args.clone()).await.is_err());
        dispatch(&t, "read_file", args.clone()).await.unwrap();
        dispatch(&t, "append_file", args.clone()).await.unwrap();
        assert!(
            dispatch(&t, "outline_file", args)
                .await
                .unwrap()
                .contains("demo")
        );
        assert!(
            dispatch(&t, "list_directory", json!({"path":other.path()}))
                .await
                .unwrap()
                .contains("ultron.py")
        );
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "def demo(): pass\n# changed"
        );
        t.app.store.undo(&t.app.session, false).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "def demo(): pass");
        for path in [
            other.path().join(".env"),
            other.path().join(".git/config"),
            t.app.store.home.join("credentials.json"),
        ] {
            assert!(
                dispatch(
                    &t,
                    "write_file",
                    json!({"file_path":path,"content":"blocked"})
                )
                .await
                .is_err()
            );
            assert!(!path.exists());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn changed_symlink_during_external_approval_cancels_write() {
        let (_dir, mut t) = fixture();
        let other = tempfile::tempdir().unwrap();
        let destination = other.path().join("new");
        let (tx, mut rx) = channel();
        t.tx = tx;
        let (result, _) = tokio::join!(
            dispatch(
                &t,
                "write_file",
                json!({"file_path":destination,"content":"test"})
            ),
            async {
                let Some(Event::Question { reply, .. }) = rx.recv().await else {
                    panic!()
                };
                std::os::unix::fs::symlink(other.path().join("redirected"), &destination).unwrap();
                reply.send("yes".into()).unwrap();
            }
        );
        assert!(result.is_err());
        assert!(!other.path().join("redirected").exists());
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
    #[cfg(unix)]
    #[tokio::test]
    async fn shell_activity_keeps_the_command_and_captured_tail_outside_the_model_budget() {
        let (_dir, mut turn) = fixture();
        turn.app.yolo = true;
        let (tx, mut rx) = channel();
        turn.tx = tx;
        let command = format!(
            "printf '%050000d' 0; echo end-of-report # {}",
            "a".repeat(640)
        );
        let result = list(&turn)
            .into_iter()
            .find(|t| t.name() == "execute_shell")
            .unwrap()
            .call(json!({"command":command}).to_string())
            .await
            .unwrap();
        assert!(result.ends_with("… truncated"));
        assert!(matches!(rx.try_recv(),Ok(Event::Tool(_,s)) if s==command));
        assert!(
            matches!(rx.try_recv(),Ok(Event::Result(_,s)) if s.starts_with("exit 0\n") && s.ends_with("end-of-report\n"))
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn promotion_keeps_one_process_output_and_id_past_the_foreground_timeout() {
        let (_dir, mut t) = fixture();
        t.app.yolo = true;
        assert_eq!(t.app.settings.foreground_promote_after_seconds, 30);
        t.app.settings.foreground_promote_after_seconds = 1;
        let out = dispatch(
            &t,
            "execute_shell",
            json!({"command":"echo before; sleep 2; echo after","timeout":1.5}),
        )
        .await
        .unwrap();
        let key = out
            .lines()
            .nth(1)
            .unwrap()
            .strip_prefix("job_id: ")
            .unwrap();
        let runs = t.app.shell_runs();
        assert_eq!(runs.len(), 1);
        assert!(runs[0].background && runs[0].id == key);
        assert!(
            dispatch(&t, "bash_status", json!({"job_id":key}))
                .await
                .unwrap()
                .contains("running")
        );
        let result = dispatch(&t, "bash_wait", json!({"job_id":key,"timeout":5}))
            .await
            .unwrap();
        assert!(result.contains("exit 0"), "{result}");
        assert_eq!(
            t.app.shell_output(key, ShellPage::From(0)).unwrap().text,
            "before\nafter\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_and_disabled_or_interactive_commands_stay_foreground() {
        let (_dir, mut t) = fixture();
        t.app.yolo = true;
        for (seconds, args) in [
            (1, json!({"command":"sleep 5","timeout":0.1})),
            (0, json!({"command":"sleep 5","timeout":0.1})),
            (
                1,
                json!({"command":"sleep 5","input":"hello","timeout":1.1}),
            ),
        ] {
            t.app.settings.foreground_promote_after_seconds = seconds;
            let err = dispatch(&t, "execute_shell", args).await.unwrap_err();
            assert!(err.to_string().contains("Timeout"));
        }
        assert!(
            t.app
                .shell_runs()
                .iter()
                .all(|run| !run.background && run.status == ShellStatus::TimedOut)
        );
        assert!(t.app.shared.jobs.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_stops_prior_background_jobs_even_while_stdin_is_blocked() {
        let (_dir, mut t) = fixture();
        t.app.yolo = true;
        let job = dispatch(&t, "bash_background", json!({"command":"sleep 12"}))
            .await
            .unwrap();
        let id = job.strip_prefix("job_id: ").unwrap();
        // Simulate a later turn filling the pipe of a non-reading job.
        t.id = super::id();
        let send = dispatch(
            &t,
            "bash_input",
            json!({"job_id":id,"input":"a".repeat(2_000_000)}),
        );
        tokio::pin!(send);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut send)
                .await
                .is_err()
        );
        assert!(t.app.interrupt());
        assert!(
            tokio::time::timeout(Duration::from_secs(3), send)
                .await
                .unwrap()
                .is_err()
        );
        let report = dispatch(&t, "bash_wait", json!({"job_id":id, "timeout":2}))
            .await
            .unwrap();
        assert!(report.contains("stopped"), "{report}");
        assert!(!t.app.interrupt());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn status_and_kill_report_actual_process_state() {
        let (_dir, mut turn) = fixture();
        turn.app.yolo = true;
        let (tx, mut rx) = channel();
        turn.tx = tx;
        let task = dispatch(
            &turn,
            "bash_background",
            json!({"command":"sleep 60","name":"demo"}),
        )
        .await
        .unwrap();
        let key = task.strip_prefix("job_id: ").unwrap();
        for (tool, expected) in [
            ("bash_status", "running"),
            ("bash_kill", "stopped"),
            ("bash_status", "stopped"),
        ] {
            let out = list(&turn)
                .into_iter()
                .find(|t| t.name() == tool)
                .unwrap()
                .call(json!({"job_id":key}).to_string())
                .await
                .unwrap();
            assert!(out.contains("demo") && out.contains(expected));
            assert!(matches!(rx.try_recv(),Ok(Event::Tool(n,id)) if n==tool && id==key));
            assert!(matches!(rx.try_recv(),Ok(Event::Result(n,body)) if n==tool && body==out));
        }
    }
    #[tokio::test]
    async fn read_counts_selected_text_lines_before_clipping_the_preview() {
        let (dir, mut t) = fixture();
        fs::write(
            dir.path().join("lines.txt"),
            format!("one\n\n{}", "abc\r\n".repeat(800)),
        )
        .unwrap();
        let (tx, mut rx) = channel();
        t.tx = tx;
        let tool = list(&t)
            .into_iter()
            .find(|tool| tool.name() == "read_file")
            .unwrap();
        for (offset, limit, label) in [
            (0, 802, "Read 802 lines"),
            (1, 1, "Read 1 line"),
            (900, 4, "Read 0 lines"),
        ] {
            let data = tool
                .call(json!({"file_path":"lines.txt","offset":offset,"limit":limit}).to_string())
                .await
                .unwrap();
            assert!(!data.contains(label));
            assert!(matches!(rx.try_recv(), Ok(Event::Tool(..))));
            let Ok(Event::Result(_, display)) = rx.try_recv() else {
                panic!("missing read result")
            };
            assert_eq!(display.lines().next(), Some(label));
            assert!(rx.try_recv().is_err());
        }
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
        assert!(result.matches("output-ok").count() >= 2);
        let key = task.strip_prefix("job_id: ").unwrap();
        assert!(
            dispatch(&t, "bash_status", json!({}))
                .await
                .unwrap()
                .contains(key)
        );
        let out = dispatch(&t, "bash_output", json!({"job_id":key,"since_byte":7}))
            .await
            .unwrap();
        assert!(out.contains("next_byte=") && out.lines().last() == Some("ok"));
    }
    #[tokio::test]
    async fn remember_reports_the_title_scope_and_id_only_after_saving() {
        let (_dir, mut t) = fixture();
        let (tx, mut rx) = channel();
        t.tx = tx;
        let tool = list(&t)
            .into_iter()
            .find(|tool| tool.name() == "remember")
            .unwrap();
        let arguments = json!({
            "title":"Test command",
            "text":"Use cargo test --workspace",
            "scope":"global"
        });
        let key = tool.call(arguments.to_string()).await.unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Event::Tool(name,label)) if name=="remember" && label=="Test command")
        );
        assert!(
            matches!(rx.try_recv(),Ok(Event::Result(name,text)) if name=="remember" && text==format!("Saved to global memory · {key}"))
        );
        assert!(
            t.app
                .store
                .memories("Test command")
                .unwrap()
                .contains("Use cargo test --workspace")
        );
        assert!(rx.try_recv().is_err());
        let result = tool.call(json!({"text":"  "}).to_string()).await.unwrap();
        assert!(result.starts_with("Error:"));
        assert!(matches!(rx.try_recv(), Ok(Event::Tool(..))));
        assert!(matches!(rx.try_recv(),Ok(Event::Result(_,text)) if text==result));
    }
    #[test]
    fn memory_title_falls_back_to_a_short_first_line() {
        assert_eq!(
            memory_title(&json!({"text":"  \n Run tests\nMore details"})),
            "Run tests"
        );
        assert_eq!(
            memory_title(&json!({"title":"","text":"文".repeat(80)})),
            format!("{}…", "文".repeat(72))
        );
    }
    #[tokio::test]
    async fn memory_demo_returns_search_results_and_deletion_title() {
        let (_dir, t) = fixture();
        let key = dispatch(
            &t,
            "remember",
            json!({"title":"Temporary demo","text":"Test phrase: the demo token is sample-47."}),
        )
        .await
        .unwrap();
        let result = dispatch(&t, "recall", json!({"query":"test PHRASE demo token"}))
            .await
            .unwrap();
        assert!(result.contains("sample-47"));
        assert_eq!(
            result,
            dispatch(&t, "list_memories", json!({})).await.unwrap()
        );
        assert_eq!(
            dispatch(&t, "forget", json!({"id":key})).await.unwrap(),
            "Forgot Temporary demo"
        );
        assert_eq!(
            dispatch(&t, "recall", json!({"query":"sample-47"}))
                .await
                .unwrap(),
            "No matching memories"
        );
    }
    #[tokio::test]
    async fn memory_tags_limits_and_clanker_spellings() {
        let (_dir, t) = fixture();
        let key = dispatch(
            &t,
            "remember",
            json!({"content":"Initial","tags":"build, release"}),
        )
        .await
        .unwrap();
        dispatch(&t, "remember", json!({"content":"Other","tags":"ci"}))
            .await
            .unwrap();
        let list = dispatch(&t, "list_memories", json!({"limit":1}))
            .await
            .unwrap();
        assert!(list.contains("Other") && !list.contains("Initial"));
        dispatch(
            &t,
            "revise_memory",
            json!({"memory_id":key,"replacement":"Updated","evidence":"README"}),
        )
        .await
        .unwrap();
        let line = dispatch(&t, "recall", json!({"tags":"other, RELEASE","n_results":1}))
            .await
            .unwrap();
        assert!(line.contains("Updated") && !line.contains("Initial"));
        assert_eq!(t.app.store.memories("build").unwrap(), line);
        assert_eq!(
            dispatch(&t, "forget", json!({"memory_id":key}))
                .await
                .unwrap(),
            "Forgot Updated"
        );
        assert!(t.app.store.memories("build").unwrap().is_empty());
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
    #[test]
    fn delivered_followups_are_not_new_input() {
        let (_dir, mut t) = fixture();
        let (tx, mut rx) = channel();
        t.tx = tx;
        t.app.queue_followup("also run tests".into());
        assert_eq!(t.take_followups().len(), 1);
        assert!(t.take_followups().is_empty());
        assert_eq!(t.recording.lock().unwrap().followups, ["also run tests"]);
        assert!(matches!(rx.try_recv(),Ok(Event::FollowUp(text)) if text=="also run tests"));
        assert!(rx.try_recv().is_err());
        assert!(t.app.take_pending().is_empty());
    }
    #[tokio::test]
    async fn session_approval_expires_on_reset() {
        let (_dir, mut t) = fixture();
        let (tx, mut rx) = channel();
        t.tx = tx;
        let (result, _) = tokio::join!(
            dispatch(&t, "execute_shell", json!({"command":"echo ok"})),
            async {
                let Some(Event::Question {
                    choices: Some(c),
                    reply,
                    ..
                }) = rx.recv().await
                else {
                    panic!()
                };
                assert_eq!(c.options[0], "No");
                reply.send(c.options[2].clone()).unwrap();
            }
        );
        assert!(result.unwrap().contains("ok"));
        assert!(t.app.shell_approved());
        t.app.reset(None).unwrap();
        assert!(!t.app.shell_approved());
    }
    #[test]
    fn interrupted_turn_retains_the_prompt_and_tool_evidence() {
        let (_dir, t) = fixture();
        let lease = t.app.store.turn_lock(&t.app.session).unwrap();
        assert!(t.app.store.turn_lock(&t.app.session).is_err());
        let guard = sessions::TurnGuard {
            turn: &t,
            input: "Review the parser",
            history: vec![],
            saved: false,
        };
        t.emit(Event::Tool("read_file".into(), "parser.rs".into()));
        t.emit(Event::Result("read_file".into(), "Read 2 lines".into()));
        drop(guard);
        drop(lease);
        let session = t.app.store.session("Review the parser").unwrap();
        assert_eq!(session.history.len(), 2);
        let history = json!(&session.history).to_string();
        assert!(history.contains("Started read_file parser.rs"));
        assert!(history.contains("Returned read_file Read 2 lines"));
        assert!(!session.transcript.last().unwrap().1.contains("parser.rs"));
        let items = session.into_activity().collect::<Vec<_>>();
        assert!(matches!(&items[..], [
            Activity::Message(_, prompt), Activity::Tool(_, path),
            Activity::Result(_, output), Activity::Interrupted
        ] if prompt == "Review the parser" && path == "parser.rs" && output == "Read 2 lines"));
        assert!(t.app.store.turn_lock(&t.app.session).is_ok());
    }
}
