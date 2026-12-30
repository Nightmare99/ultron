use super::*;
use std::time::Instant;
use tokio::sync::watch;
use tools::arg;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentLimits {
    pub max_concurrent: usize,
    pub timeout_seconds: u64,
    pub max_tokens: u64,
    pub repeated_failure_limit: usize,
}
impl Default for AgentLimits {
    fn default() -> Self {
        Self {
            max_concurrent: 3,
            timeout_seconds: 900,
            max_tokens: 200_000,
            repeated_failure_limit: 3,
        }
    }
}
impl AgentLimits {
    fn lower(mut self, a: &V) -> Self {
        if let Some(n) = a["max_tokens"].as_u64() {
            self.max_tokens = self.max_tokens.min(n)
        }
        if let Some(n) = a["timeout_seconds"].as_u64() {
            self.timeout_seconds = self.timeout_seconds.min(n)
        }
        self
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    TimedOut,
    Cancelled,
}
impl AgentStatus {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentActivity {
    pub seconds: u64,
    pub tool: String,
    pub input: String,
    pub result: String,
    pub failed: bool,
}
impl std::fmt::Display for AgentActivity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} → {}", self.tool, self.input, self.result)
    }
}

/// One session-local run. The preview is transient and the final report is
/// unabridged. Tool entries contain short summaries, never a second transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentRun {
    pub id: String,
    pub name: String,
    pub model: String,
    pub task: String,
    pub status: AgentStatus,
    pub seconds: u64,
    pub timeout_seconds: u64,
    pub tokens: u64,
    pub max_tokens: u64,
    pub current_tool: Option<String>,
    pub pending: Vec<String>,
    pub activity: Vec<AgentActivity>,
    pub preview: String,
    pub report: String,
    pub workspace: Option<PathBuf>,
    pub changes: Vec<String>,
}

#[derive(Default)]
pub(super) struct Progress {
    limits: AgentLimits,
    start: Option<Instant>,
    elapsed: Option<Duration>,
    pending: Vec<String>,
    history: Vec<AgentActivity>,
    pub(super) current_tool: Option<String>,
    pub(super) preview: String,
    tokens: u64,
    failure: Option<(String, usize)>,
}
impl Progress {
    pub fn take_instructions(&mut self) -> Vec<Message> {
        self.pending
            .drain(..)
            .map(|text| Message::user(format!("Follow-up instructions\n{text}")))
            .collect()
    }
    pub fn charge(&mut self, i: u64, o: u64) -> Result<()> {
        self.tokens = self.tokens.saturating_add(i).saturating_add(o);
        self.check()
    }
    pub fn check(&self) -> Result<()> {
        ensure!(self.tokens < self.limits.max_tokens, "budget_exceeded");
        if let Some((_, count)) = &self.failure {
            ensure!(
                *count < self.limits.repeated_failure_limit.max(1),
                "stalled"
            )
        }
        Ok(())
    }
    fn seconds(&self) -> u64 {
        self.elapsed
            .or_else(|| self.start.map(|s| s.elapsed()))
            .unwrap_or_default()
            .as_secs()
    }
    pub fn record(&mut self, tool: &str, args: &str, out: &str) {
        self.current_tool = None;
        let result = out.lines().next().unwrap_or_default();
        let failed =
            out.starts_with("Error:") || (tool == "execute_shell" && !result.ends_with("exit 0"));
        let activity = AgentActivity {
            seconds: self.seconds(),
            tool: tool.to_owned(),
            input: clip(args, 180),
            result: clip(result, 200),
            failed,
        };
        self.failure = if failed {
            let entry = activity.to_string();
            let count = self
                .failure
                .as_ref()
                .filter(|(msg, _)| msg == &entry)
                .map_or(1, |(_, n)| n + 1);
            Some((entry, count))
        } else {
            None
        };
        self.history.push(activity);
    }
}
// A foreground delegation belongs to its calling turn. Detached tasks live
// until explicitly stopped or the session ends.
struct Foreground(tokio::task::AbortHandle);
impl Drop for Foreground {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn parent_report(text: &str) -> String {
    let mut words = text.split_whitespace();
    if let Some(word) = words.nth(800) {
        let end = word.as_ptr() as usize - text.as_ptr() as usize;
        format!(
            "{}\n… Full report in /tasks",
            clip(text[..end].trim_end(), 16000)
        )
    } else {
        clip(text, 16000)
    }
}

struct Outcome {
    status: AgentStatus,
    report: String,
    workspace: PathBuf,
    changes: Vec<String>,
}

pub(super) struct Run {
    name: String,
    model: String,
    task: String,
    submitted: Instant,
    state: watch::Receiver<Option<Outcome>>,
    progress: Arc<Mutex<Progress>>,
    abort: tokio::task::AbortHandle,
    cancel: CancellationToken,
}
impl Run {
    pub fn stop(&self) {
        self.cancel.cancel();
        self.abort.abort();
        let mut p = self.progress.lock().unwrap();
        if p.elapsed.is_none() {
            p.elapsed = p.start.map(|s| s.elapsed());
        }
    }
    fn snapshot(&self, id: &str) -> AgentRun {
        let state = self.state.borrow();
        let p = self.progress.lock().unwrap();
        let status = if let Some(outcome) = state.as_ref() {
            outcome.status
        } else if self.abort.is_finished() || self.cancel.is_cancelled() {
            AgentStatus::Cancelled
        } else if p.start.is_some() {
            AgentStatus::Running
        } else {
            AgentStatus::Queued
        };
        AgentRun {
            id: id.into(),
            name: self.name.clone(),
            model: self.model.clone(),
            task: self.task.clone(),
            status,
            seconds: p.seconds(),
            timeout_seconds: p.limits.timeout_seconds,
            tokens: p.tokens,
            max_tokens: p.limits.max_tokens,
            current_tool: p.current_tool.clone().filter(|_| status.active()),
            pending: p.pending.clone(),
            activity: p.history.clone(),
            preview: if status.active() {
                p.preview.clone()
            } else {
                String::new()
            },
            report: state.as_ref().map(|s| s.report.clone()).unwrap_or_default(),
            workspace: state.as_ref().map(|s| s.workspace.clone()),
            changes: state
                .as_ref()
                .map(|s| s.changes.clone())
                .unwrap_or_default(),
        }
    }
    pub fn report(&self, id: &str, full: bool) -> String {
        let run = self.snapshot(id);
        let mut summary = match run.status {
            AgentStatus::Queued => "queued".into(),
            AgentStatus::Running => "running".into(),
            AgentStatus::Cancelled => "cancelled".into(),
            AgentStatus::TimedOut => "timed_out".into(),
            AgentStatus::Failed => format!("Failed: {}", run.report),
            AgentStatus::Succeeded => format!("success\n{}", run.report),
        };
        if let Some(root) = run.workspace {
            summary = format!(
                "Workspace {} · changes {:?}\n{summary}",
                root.display(),
                run.changes
            );
            if !full {
                summary = parent_report(&summary);
            }
        }
        let mut report = format!(
            "{id}  {} · {} · {}\n{}/{}s · {}/{} tokens\n{summary}",
            run.name,
            run.model,
            run.task,
            run.seconds,
            run.timeout_seconds,
            run.tokens,
            run.max_tokens
        );
        if full && !run.preview.is_empty() {
            report += &format!("\n{}", run.preview);
        }
        for entry in &run.pending {
            report += &format!("\nQueued · {entry}")
        }
        let first = if full {
            0
        } else {
            run.activity.len().saturating_sub(12)
        };
        for entry in &run.activity[first..] {
            report += &format!("\n{entry}")
        }
        report
    }
}
impl Backend {
    /// Newest submissions first, with stable IDs even as jobs leave the queue.
    pub fn agent_runs(&self) -> Vec<AgentRun> {
        let runs = self.shared.runs.lock().unwrap();
        let mut ordered = runs.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|(_, r)| std::cmp::Reverse(r.submitted));
        ordered.into_iter().map(|(id, r)| r.snapshot(id)).collect()
    }
    pub fn agents_running(&self) -> bool {
        self.shared
            .runs
            .lock()
            .unwrap()
            .values()
            .any(|r| !r.abort.is_finished())
    }
    pub fn stop_agent(&self, key: &str) -> Result<()> {
        let map = self.shared.runs.lock().unwrap();
        map.get(key).context("Unknown task")?.stop();
        Ok(())
    }
    pub fn steer(&self, key: &str, message: &str) -> Result<()> {
        let map = self.shared.runs.lock().unwrap();
        let run = map.get(key).context("Unknown task")?;
        ensure!(
            !run.cancel.is_cancelled() && !run.abort.is_finished() && run.state.borrow().is_none(),
            "Task already finished"
        );
        ensure!(!message.trim().is_empty(), "Missing follow-up");
        run.progress.lock().unwrap().pending.push(message.into());
        Ok(())
    }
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
            .kill_on_drop(true)
            .current_dir(&source.root)
            .output()
            .await?;
        ensure!(result.status.success(), "Unable to enumerate local changes");
        ensure!(
            result.status.success(),
            "Could not list local changes for the worktree"
        );
        for rel in result.stdout.split(|b| *b == 0).filter(|b| !b.is_empty()) {
            let name = std::str::from_utf8(rel)?;
            ensure!(
                !source.root.join(name).is_symlink(),
                "Cannot snapshot a symbolic link into an isolated worktree"
            );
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

pub(super) async fn delegate(t: &Turn, n: &str, a: &V) -> Result<String> {
    let runs = &t.app.shared.runs;
    let _foreground;
    let key = if n == "spawn_subagent" {
        let name = arg(a, "name").or_else(|_| arg(a, "agent_name"))?;
        ensure!(
            a["isolation"].is_null()
                || matches!(a["isolation"].as_str(), Some("worktree" | "shared")),
            "Expected shared or worktree isolation"
        );
        let entry = t.app.store.entry("agents", name)?;
        t.emit(Event::Notice(format!("Starting {name}")));
        let mut child = t.clone();
        let limits = t.app.settings.subagents.clone().lower(a);
        let slots = {
            let mut pool = t.app.shared.slots.lock().unwrap();
            let limit = limits.max_concurrent.clamp(1, 128);
            let (size, slots) =
                pool.get_or_insert_with(|| (limit, Arc::new(tokio::sync::Semaphore::new(limit))));
            if *size != limit && Arc::strong_count(slots) == 1 {
                *size = limit;
                *slots = Arc::new(tokio::sync::Semaphore::new(limit));
            }
            slots.clone()
        };
        let progress = Arc::new(Mutex::new(Progress {
            limits: limits.clone(),
            ..Default::default()
        }));
        child.progress = Some(progress.clone());
        child.images = Default::default();
        child.evidence = Default::default();
        child.recording = Default::default();
        child.checkpoint = Default::default();
        child.guidance = Default::default();
        child.cancel = Default::default();
        child.app.session = id();
        child.id = id();
        let key = child.app.session.clone();
        let task = arg(a, "task").or_else(|_| arg(a, "prompt"))?.to_string();

        if let Some(model) = entry.meta["model"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "inherit")
        {
            ensure!(
                model.contains(':') || child.app.models().iter().any(|n| n == model),
                "Unknown agent model {model}. Set an alias in /model or use provider:model."
            );
            child.app.model = model.into()
        }
        let allow = entry
            .meta
            .get("tools")
            .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
            .transpose()
            .context("Agent tools must be a YAML list of tool names")?
            .map(|names| names.into_iter().map(|n| n.trim().to_owned()).collect());

        let model = child.app.model.clone();
        let description = task.clone();
        let submitted = Instant::now();
        let (send, state) = watch::channel(None);
        let monitor = progress.clone();
        let isolated = a["isolation"] == "worktree";
        let source = t.app.store.clone();
        child.app.shared = Arc::new(Shared {
            parent_session: Some(t.app.session.clone()),
            shell: t.app.shared.shell.clone(),
            ..Default::default()
        });
        child.log("INFO", "agent.queued");
        let cancel = child.cancel.clone();
        let mut runs = runs.lock().unwrap();
        ensure!(!t.cancel.is_cancelled(), "Interrupted");
        let handle = tokio::spawn(async move {
            let _cancel_on_drop = child.cancel.clone().drop_guard();
            let Ok(_slot) = slots.acquire().await else {
                return;
            };
            child.log("INFO", "agent.start");
            let started = Instant::now();
            monitor.lock().unwrap().start = Some(started);
            let operation = async {
                let key = child.app.session.clone();
                if isolated {
                    let prefix = tokio::process::Command::new("git")
                        .args(["rev-parse", "--show-prefix"])
                        .current_dir(&source.root)
                        .kill_on_drop(true)
                        .output()
                        .await?;
                    ensure!(
                        prefix.status.success()
                            && prefix.stdout.iter().all(u8::is_ascii_whitespace),
                        "Worktree isolation needs a Git repository root"
                    );
                    let dir = source.home.join("trees").join(&key);
                    fs::create_dir_all(dir.parent().unwrap())?;
                    let result = tokio::process::Command::new("git")
                        .current_dir(&source.root)
                        .args(["worktree", "add", "--detach"])
                        .arg(&dir)
                        .arg("HEAD")
                        .kill_on_drop(true)
                        .output()
                        .await?;
                    ensure!(result.status.success(), "Git worktree creation failed");
                    child.app.store = Store::new(dir, source.home.clone())?;
                    snapshot(&source, &child.app.store).await?;
                }
                let prompt = format!(
                    "{}\nSpecialist instructions\n{}\nKeep your final report under 800 words.",
                    child.prompt(),
                    entry.text
                );
                child
                    .run(&mut vec![], Message::user(task), prompt, allow)
                    .await
            };
            let result =
                tokio::time::timeout(Duration::from_secs(limits.timeout_seconds), operation).await;
            monitor.lock().unwrap().elapsed = Some(started.elapsed());
            let changes = child
                .app
                .store
                .changes(&child.app.session)
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.path.display().to_string())
                .collect::<Vec<_>>();
            let (status, report) = match result {
                Err(_) => (AgentStatus::TimedOut, String::new()),
                Ok(Err(e)) => (AgentStatus::Failed, format!("{e:#}")),
                Ok(Ok(text)) => (AgentStatus::Succeeded, text),
            };
            child.log(
                if status == AgentStatus::Succeeded {
                    "INFO"
                } else {
                    "WARNING"
                },
                &format!(
                    "agent.finish status={status:?} elapsed_ms={} changes={}",
                    started.elapsed().as_millis(),
                    changes.len()
                ),
            );
            send.send_replace(Some(Outcome {
                status,
                report,
                workspace: child.app.store.root.clone(),
                changes,
            }));
            child.emit(Event::Notice(format!(
                "Agent {} finished",
                child.app.session
            )));
        });
        runs.insert(
            key.clone(),
            Run {
                name: name.to_owned(),
                model,
                task: description,
                submitted,
                state,
                progress,
                abort: handle.abort_handle(),
                cancel,
            },
        );
        if a["background"] == true {
            return Ok(format!("id: {key}"));
        }
        _foreground = Foreground(handle.abort_handle());
        key
    } else if n == "subagent_status" && a["task_id"].is_null() && a["id"].is_null() {
        return Ok(t.app.agents());
    } else {
        arg(a, "task_id").or_else(|_| arg(a, "id"))?.into()
    };
    match n {
        "subagent_stop" => t.app.stop_agent(&key)?,
        "subagent_message" => t.app.steer(&key, arg(a, "message")?)?,
        "subagent_wait" | "spawn_subagent" => {
            let mut state = runs
                .lock()
                .unwrap()
                .get(&key)
                .context("Unknown task")?
                .state
                .clone();
            if state.borrow().is_none() {
                if n == "subagent_wait" {
                    let secs = a["timeout_seconds"].as_u64().unwrap_or(30).min(60);
                    let _ = tokio::time::timeout(Duration::from_secs(secs), state.changed()).await;
                } else {
                    let _ = state.changed().await;
                }
            }
        }
        _ => {}
    }
    Ok(runs
        .lock()
        .unwrap()
        .get(&key)
        .context("Unknown task")?
        .report(&key, false))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_parent_reports_without_splitting_unicode() {
        let input = "日本語 ".repeat(805);
        let report = parent_report(&input);
        assert_eq!(report.matches("日本語").count(), 800);
        assert!(report.ends_with("/tasks"));
    }
    #[test]
    fn budgets_can_only_be_lowered() {
        let mut p = Progress {
            limits: AgentLimits::default().lower(&json!({"max_tokens":6,"timeout_seconds":9999})),
            ..Default::default()
        };
        assert_eq!(p.limits.timeout_seconds, 900);
        assert!(p.charge(1, 2).is_ok());
        assert!(p.charge(1, 2).is_err());
    }
    #[test]
    fn identical_consecutive_failures_stop_the_run() {
        let mut p = Progress::default();
        for _ in 0..2 {
            p.record("read_file", "a", "Error: missing");
        }
        p.record("read_file", "b", "OK");
        assert!(p.check().is_ok());
        for _ in 0..3 {
            p.record("read_file", "a", "Error: missing");
        }
        assert!(p.check().is_err());
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use crate::test_provider::*;

    #[tokio::test]
    async fn interrupt_drops_a_waiting_agent_and_leaves_the_session_usable() {
        let (dir, app, server) = setup().await;
        let agents = dir.path().join(".agents/agents");
        fs::create_dir_all(&agents).unwrap();
        fs::write(
            agents.join("review.md"),
            "---\nname: wait-test\ndescription: Pause for input\n---\nWait.",
        )
        .unwrap();
        let (tx, _rx) = channel();
        let interrupt = async {
            let (connection, _) = tokio::time::timeout(Duration::from_secs(5), server.accept())
                .await
                .unwrap()
                .unwrap();
            let run = app.agent_runs().pop().unwrap();
            assert_eq!(run.status, AgentStatus::Running);
            app.steer(&run.id, "Check the tests").unwrap();
            assert_eq!(app.agent_runs()[0].pending, ["Check the tests"]);
            assert!(app.interrupt());
            drop(connection);
        };
        let (answer, _) = tokio::join!(
            app.turn("/agent wait-test Hello".into(), None, tx.clone()),
            interrupt
        );
        assert!(answer.unwrap_err().to_string().contains("Interrupted"));
        tokio::time::timeout(Duration::from_secs(2), async {
            while app.agents_running() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let cancelled = app.agent_runs().pop().unwrap();
        assert_eq!(cancelled.status, AgentStatus::Cancelled);
        assert!(app.steer(&cancelled.id, "Already stopped").is_err());
        let (next, _) = tokio::join!(
            app.turn("New prompt".into(), None, tx),
            respond(&server, json!({"content":"Ready again."}), 200)
        );
        assert_eq!(next.unwrap(), "Ready again.");
    }

    #[tokio::test]
    async fn custom_agent_uses_its_model_tools_and_returns_results_to_the_parent() {
        let (dir, mut app, server) = setup().await;
        let agents = dir.path().join(".agents/agents");
        fs::create_dir_all(&agents).unwrap();
        fs::write(agents.join("auditor.md"),"---\nname: fixture-auditor\ndescription: Inspect the example\nmodel: ollama:secondary\ntools: [read_file]\n---\nReport only verified facts.").unwrap();
        fs::write(dir.path().join("input.txt"), "verified data").unwrap();
        app.settings
            .options
            .insert("ollama:secondary".into(), app.options());
        let skill = app.store.home.join("skills/fixture-skill");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"),"---\nname: fixture-skill\ndescription: Inspect this example\n---\nVerify before publishing.").unwrap();
        let mock = tokio::spawn(async move {
            let first = respond(
                &server,
                call(
                    "delegate",
                    "spawn_subagent",
                    json!({"name":"fixture-auditor","task":"Inspect input"}),
                ),
                200,
            )
            .await;
            assert_eq!(first["model"], "test");
            assert!(
                first["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Verify before publishing.")
            );
            let child = respond(
                &server,
                call("read", "read_file", json!({"file_path":"input.txt"})),
                200,
            )
            .await;
            assert_eq!(child["model"], "secondary");
            assert!(
                child["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Report only verified facts.")
            );
            assert_eq!(child["tools"].as_array().unwrap().len(), 1);
            assert_eq!(child["tools"][0]["function"]["name"], "read_file");
            let (result, _) = respond_with_usage(
                &server,
                json!({"content":"Verified by auditor."}),
                200,
                json!({"prompt_tokens":150,"completion_tokens":50}),
            )
            .await;
            assert!(result.to_string().contains("verified data"));
            let parent = respond(&server, json!({"content":"Final report."}), 200).await;
            assert_eq!(parent["model"], "test");
            assert!(parent.to_string().contains("Verified by auditor."));
            let direct = respond(&server, json!({"content":"Direct result."}), 200).await;
            assert_eq!(direct["model"], "secondary");
            assert!(direct.to_string().contains("Direct task"));
        });
        let (tx, _rx) = channel();
        let answer = app
            .turn("$fixture-skill Check it".into(), None, tx.clone())
            .await
            .unwrap();
        assert_eq!(answer, "Final report.");
        assert!(app.agents().contains("Verified by auditor."));
        let report = app.usage().unwrap();
        let worker = report
            .rows
            .iter()
            .find(|r| r.kind == UsageKind::Subagent)
            .unwrap();
        assert_eq!(worker.model, "ollama:secondary");
        assert_eq!(worker.tokens(), 200);
        assert_eq!(report.total().requests, 4);
        let report = app
            .turn("/agent fixture-auditor Direct task".into(), None, tx)
            .await
            .unwrap();
        mock.await.unwrap();
        assert!(report.contains("Direct result."));
        let runs = app.agent_runs();
        assert_eq!(runs[0].task, "Direct task");
        assert_eq!(runs[1].name, "fixture-auditor");
        assert_eq!(runs[1].status, AgentStatus::Succeeded);
        assert_eq!(runs[1].report, "Verified by auditor.");
        assert_eq!(runs[1].activity[0].tool, "read_file");
        assert!(!runs[1].activity[0].failed && runs[1].preview.is_empty());
        assert_eq!(app.store.session(&app.session).unwrap().transcript.len(), 4);
    }
}
