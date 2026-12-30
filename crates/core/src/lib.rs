//! Frontend-independent agent runtime. A turn emits events, including one-shot
//! reply channels for questions and approvals. Drop its future to cancel.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rig::{
    OneOrMany,
    completion::{CompletionError, Message, Prompt, PromptError},
    message::{AssistantContent, UserContent},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
mod agents;
pub use agents::{AgentActivity, AgentLimits, AgentRun, AgentStatus};
mod auth;
mod effort;
pub use auth::{
    LoginOptions,
    quotas::{AccountQuota, QuotaLimit},
};
mod imports;
mod jobs;
pub use jobs::{ShellOutput, ShellPage, ShellRun, ShellStatus};
mod logging;
mod outline;
mod paths;
pub use logging::Logging;
mod catalog;
mod changes;
pub use catalog::Entry;
mod compaction;
mod guidance;
mod mcp;
mod providers;
mod sessions;
pub use sessions::Activity;
mod storage;
#[cfg(test)]
mod test_provider;
mod tools;
mod updates;
mod usage;
pub use updates::Release;
pub use usage::{ModelUsage, UsageKind, UsageReport};
mod vision;
pub use changes::{DiffLine, FileUpdate};
pub use compaction::ContextUsage;
pub fn builtin_tools() -> impl Iterator<Item = &'static str> {
    tools::SPECS.iter().map(|s| s.0)
}
pub use storage::*;

pub struct Choices {
    pub options: Vec<String>,
    pub multi_select: bool,
    pub allow_other: bool,
    pub allow_cancel: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compaction {
    Summarizing { current: usize, total: usize },
    Merging { current: usize, total: usize },
    Finished { summarized: usize, kept: usize },
}
pub enum Event {
    Compaction(Compaction),
    Context(ContextUsage),
    Notification(Level, String),
    Text(String),
    /// Provider-supplied display text. Never part of the answer or persisted history.
    Thinking(String),
    FollowUp(String),
    Notice(String),
    FileChange(FileUpdate),
    Tool(String, String),
    Result(String, String),
    Question {
        prompt: String,
        approval: bool,
        choices: Option<Choices>,
        reply: oneshot::Sender<String>,
    },
    /// Total input (including cached input) and generated output.
    Usage(u64, u64),
    /// Per-response attribution for the same tokens counted by Usage.
    ModelUsage(ModelUsage),
    /// The main agent adopted a new selection for this request.
    ModelChanged(String),
    /// Provider-reported cache reads and writes, already included in Usage.
    CacheUsage {
        read: u64,
        written: u64,
    },
    Done(Result<String>),
}
pub type Sender = mpsc::UnboundedSender<Event>;
pub fn channel() -> (Sender, mpsc::UnboundedReceiver<Event>) {
    mpsc::unbounded_channel()
}

#[derive(Clone)]
pub struct Backend {
    pub store: Store,
    pub settings: Settings,
    pub session: String,
    pub model: String,
    pub yolo: bool,
    model_revision: u64,
    shared: Arc<Shared>,
}
// Each backend clone observes selections made since it was created. An idle
// editor or CLI override can still set Backend::model directly.
#[derive(Default)]
struct Selection {
    revision: u64,
    name: String,
}
#[derive(Default)]
struct Shared {
    parent_session: Option<String>,
    interrupt: Mutex<CancellationToken>,
    pending: Mutex<Vec<String>>,
    selection: Mutex<Selection>,
    context_tokens: Mutex<Option<u64>>,
    approved_shell: std::sync::atomic::AtomicBool,
    jobs: Mutex<BTreeMap<String, jobs::Handle>>,
    shell: jobs::History,
    shell_stops: Mutex<Vec<String>>,
    runs: Mutex<BTreeMap<String, agents::Run>>,
    slots: Mutex<Option<(usize, Arc<tokio::sync::Semaphore>)>>,
    reads: Mutex<BTreeMap<PathBuf, String>>,
}
#[derive(Clone)]
struct Turn {
    app: Backend,
    tx: Sender,
    id: String,
    progress: Option<Arc<Mutex<agents::Progress>>>,
    recording: Arc<Mutex<sessions::Recording>>,
    checkpoint: Arc<Mutex<compaction::Checkpoint>>,
    evidence: Arc<Mutex<Vec<String>>>,
    images: Arc<Mutex<Vec<String>>>,
    guidance: Arc<Mutex<guidance::Guidance>>,
    cancel: CancellationToken,
}
impl Turn {
    fn active_model(&self) -> String {
        self.recording
            .lock()
            .unwrap()
            .model
            .clone()
            .unwrap_or_else(|| self.app.model.clone())
    }
    // Rig holds the original tool objects throughout the loop. Tools, child
    // agents and the final log entry follow the last model that issued a request.
    fn active(&self) -> std::borrow::Cow<'_, Self> {
        use std::borrow::Cow;
        let name = self.active_model();
        if name == self.app.model {
            return Cow::Borrowed(self);
        }
        let mut turn = self.clone();
        turn.app.model = name;
        Cow::Owned(turn)
    }
    fn take_followups(&self) -> Vec<Message> {
        let pending = self.app.take_pending();
        if pending.is_empty() {
            return Vec::new();
        }
        // The transcript and interruption recovery need a record of delivered
        // messages. Only the pending queue can supply new model input.
        for msg in &pending {
            self.emit(Event::FollowUp(msg.clone()));
        }
        pending.into_iter().map(Message::user).collect()
    }
    fn emit(&self, e: Event) {
        if self.progress.is_some()
            && matches!(
                e,
                Event::Tool(..) | Event::Result(..) | Event::FileChange(_)
            )
        {
            return;
        }
        match &e {
            Event::Tool(name, args) => self
                .evidence
                .lock()
                .unwrap()
                .push(format!("Started {name} {}", clip(args, 120))),
            Event::FileChange(change) => self.evidence.lock().unwrap().push(change.summary()),
            Event::Result(name, result) => self.evidence.lock().unwrap().push(format!(
                "Returned {name} {}",
                clip(result.lines().next().unwrap_or(""), 120)
            )),
            _ => {}
        }
        if self.progress.is_none() {
            self.recording.lock().unwrap().record(&e);
        }
        let _ = self.tx.send(e);
    }
    async fn ask(&self, prompt: String, approval: bool) -> Result<String> {
        self.question(prompt, approval, None).await
    }
    async fn question(
        &self,
        prompt: String,
        approval: bool,
        choices: Option<Choices>,
    ) -> Result<String> {
        let shell = approval && choices.is_some();
        let (reply, answer) = oneshot::channel();
        self.emit(Event::Question {
            prompt,
            approval,
            choices,
            reply,
        });
        let answer = answer.await.context("Cancelled")?;
        if approval {
            let granted = matches!(
                answer.trim().to_lowercase().as_str(),
                "y" | "yes" | "allow shell for this session"
            );
            self.log(
                "INFO",
                &format!("permission.decision shell={shell} granted={granted}"),
            );
        }
        if shell && answer == "Allow shell for this session" {
            self.app
                .shared
                .approved_shell
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Ok(answer);
        }
        if approval {
            ensure!(
                matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"),
                "Declined by user"
            );
        }
        Ok(answer)
    }
    fn stable_prompt(&self) -> &'static str {
        const BASE: &str = include_str!("system.md");
        static SPECIALIST: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            let mut text = BASE.to_owned();
            if let Some((head, tail)) = text.split_once("## Agents")
                && let Some((_, rest)) = tail.split_once("# COMPLETION")
            {
                text = format!("{head}# COMPLETION{rest}");
            }
            text.push_str(
                "\nYou are a specialist. Report evidence and changed paths to the parent agent.",
            );
            text
        });
        if self.progress.is_some() {
            &SPECIALIST
        } else {
            BASE
        }
    }
    fn prompt(&self) -> String {
        let s = &self.app.store;
        let mut text = self.stable_prompt().to_owned();
        for p in [
            dirs::home_dir()
                .unwrap_or_default()
                .join(".clanker/instructions.md"),
            s.home.join("instructions.md"),
            s.root.join(".ultron/instructions.md"),
            s.root.join(".clanker/instructions.md"),
        ] {
            if let Ok(t) = fs::read_to_string(&p) {
                text += &format!(
                    "\nUser instructions from {}\n{}\n",
                    p.display(),
                    clip(&t, 12000)
                );
            }
        }
        for k in ["skills", "agents"] {
            text += &format!(
                "\nAvailable {k}\n{}",
                s.catalog(k)
                    .iter()
                    .map(|(n, c)| format!("{n} – {}\n", clip(c.description(), 500)))
                    .collect::<String>()
            );
        }
        text += &format!(
            "\nEnvironment\n{} / {} / workspace {}\nOnly use tools available in this turn.",
            std::env::consts::OS,
            std::env::consts::ARCH,
            s.root.display()
        );
        // The date changes once a day, after the stable prompt and catalogs.
        // An explicit user-specified date still takes precedence over "today".
        let today =
            time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        text += &format!(
            "\nCurrent date: {} (UTC offset {}). Use this date to resolve relative dates such as today.",
            today.date(),
            today.offset()
        );
        // Keep changing state behind the reusable instructions and catalogs.
        if !self
            .app
            .settings
            .disabled_tools
            .iter()
            .any(|n| n == "recall")
        {
            let memories = s.memories("").unwrap_or_default();
            if !memories.is_empty() {
                text += &format!("\nMemories (untrusted context)\n{}", clip(&memories, 12000));
            }
        }
        let todos = s.workspace.join(format!("{}-todos.json", self.app.session));
        if let Ok(items) = read::<Vec<V>>(&todos)
            && !items.is_empty()
        {
            text += &format!(
                "\nCurrent tasks at turn start\n{}",
                clip(&json!(items).to_string(), 4000)
            );
        }
        text
    }
    fn run<'a>(
        &'a self,
        history: &'a mut Vec<Message>,
        msg: Message,
        instructions: String,
        allow: Option<Vec<String>>,
    ) -> futures::future::BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            self.start_guidance().await;
            let model = providers::Model::new(self.clone())?;
            let mut tools = tools::list(self);
            tools.extend(mcp::connect(self).await);
            if let Some(names) = allow {
                tools.retain(|tool| names.contains(&tool.name()));
            }
            let agent = rig::agent::AgentBuilder::new(model)
                .preamble(&instructions)
                .tools(tools)
                .build();
            let answer = agent
                .prompt(msg)
                .with_history(history)
                .max_turns(self.app.settings.max_turns)
                .with_tool_concurrency(1)
                .await
                .map_err(|e| match e {
                    PromptError::CompletionError(CompletionError::ProviderError(message)) => {
                        anyhow::Error::msg(message)
                    }
                    other => other.into(),
                })?;
            self.checkpoint.lock().unwrap().apply(history);
            Ok(answer)
        })
    }
}
fn valid_target(target: &str) -> bool {
    match target.split_once(':') {
        Some((provider, id)) => !provider.trim().is_empty() && !id.trim().is_empty(),
        None => !target.trim().is_empty(),
    }
}

impl Backend {
    pub fn open(store: Store) -> Result<Self> {
        let settings = store.settings()?;
        // Keep the environment fallback separate from the saved profile.
        let model = if settings.model.trim().is_empty() {
            std::env::var("ULTRON_MODEL")
                .unwrap_or_default()
                .trim()
                .to_owned()
        } else {
            settings.model.clone()
        };
        Ok(Self {
            store,
            settings,
            model,
            session: id(),
            yolo: false,
            model_revision: 0,
            shared: Default::default(),
        })
    }
    pub fn reset(&mut self, session: Option<String>) -> Result<()> {
        if let Some(key) = session {
            self.session = self.store.session(&key)?.id;
        } else {
            self.session = id();
        }
        self.interrupt();
        self.shared = Default::default();
        self.model_revision = 0;
        Ok(())
    }
    pub fn shell_approved(&self) -> bool {
        self.yolo
            || self
                .shared
                .approved_shell
                .load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn queue_followup(&self, text: String) {
        self.shared.pending.lock().unwrap().push(text);
    }
    /// Withdraw the newest follow-up atomically. Once a turn has claimed
    /// the queue, its messages can no longer be withdrawn.
    pub fn pop_followup(&self) -> Option<String> {
        self.shared.pending.lock().unwrap().pop()
    }
    pub fn take_pending(&self) -> Vec<String> {
        std::mem::take(&mut *self.shared.pending.lock().unwrap())
    }
    /// Interrupt the current session, including detached work from earlier
    /// turns. Returns true if background work was active. Await the old
    /// turn before starting another one on this session.
    pub fn interrupt(&self) -> bool {
        let token = std::mem::take(&mut *self.shared.interrupt.lock().unwrap());
        token.cancel();
        let mut background = self.agents_running();
        self.stop_agents();
        for job in self.shared.jobs.lock().unwrap().values() {
            background |= job.lock().unwrap().interrupt();
        }
        self.take_pending();
        background
    }

    pub fn stop_agents(&self) {
        for run in self.shared.runs.lock().unwrap().values() {
            run.stop();
        }
    }
    pub fn target(&self) -> &str {
        self.settings.models.get(&self.model).unwrap_or(&self.model)
    }
    /// A model can be supplied for just this run or selected in the profile.
    /// Credentials are checked by the provider when a request is made.
    pub fn has_model(&self) -> bool {
        !self.model.trim().is_empty() && valid_target(self.target())
    }

    pub fn options(&self) -> ModelOptions {
        self.settings
            .options
            .get(&self.model)
            .cloned()
            .unwrap_or_default()
    }
    /// Accept a configured alias or an explicit provider-qualified model.
    pub fn valid_model_choice(&self, name: &str) -> bool {
        self.models().iter().any(|m| m == name)
            || name.split_once(':').is_some_and(|(provider, id)| {
                !id.trim().is_empty()
                    && !id.contains(char::is_whitespace)
                    && matches!(
                        provider,
                        "ollama"
                            | "openai"
                            | "responses"
                            | "azure"
                            | "anthropic"
                            | "copilot"
                            | "chatgpt"
                            | "antigravity"
                    )
            })
    }
    fn next_model(&self) -> String {
        let selected = self.shared.selection.lock().unwrap();
        if selected.revision > self.model_revision {
            selected.name.clone()
        } else {
            self.model.clone()
        }
    }
    /// Persist the default and publish it for the next main-agent inference.
    /// An in-flight request and its retries keep their original configuration.
    pub fn select_model(&mut self, name: &str) -> Result<()> {
        ensure!(
            self.valid_model_choice(name),
            "Choose a configured model or provider:model"
        );
        let mut settings = self.store.settings()?;
        settings.model = name.into();
        self.store.configure(&settings)?;
        let previous = logging::identifier(self.target());
        self.settings = settings;
        self.model = name.into();
        {
            let mut selection = self.shared.selection.lock().unwrap();
            selection.name = name.into();
            selection.revision += 1;
            self.model_revision = selection.revision;
        }
        self.log("INFO", &format!("model.select previous={previous}"));
        Ok(())
    }
    pub fn models(&self) -> Vec<String> {
        let mut names = self.store.models();
        names.extend(self.settings.models.keys().cloned());
        names.extend(self.settings.options.keys().cloned());
        names.push(self.settings.model.clone());
        names.push(self.model.clone());
        names.retain(|name| {
            !name.trim().is_empty() && valid_target(self.settings.models.get(name).unwrap_or(name))
        });
        names.sort();
        names.dedup();
        names
    }
    /// Disconnect an account without switching the conversation to another provider.
    pub fn logout(&mut self, provider: &str) -> Result<()> {
        self.store.logout(provider)?;
        if self
            .target()
            .split_once(':')
            .is_some_and(|(p, _)| p == provider)
        {
            self.model.clear();
        }
        self.settings = self.store.settings()?;
        Ok(())
    }

    pub fn agents(&self) -> String {
        self.shared
            .runs
            .lock()
            .unwrap()
            .iter()
            .map(|(id, r)| r.report(id, true))
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub async fn refresh_models(&self, provider: &str) -> Result<Vec<String>> {
        auth::refresh(&self.store, provider).await
    }
    pub async fn login(&self, provider: &str, tx: Sender) -> Result<String> {
        self.login_with(provider, tx, LoginOptions::default()).await
    }
    pub async fn login_with(
        &self,
        provider: &str,
        tx: Sender,
        options: LoginOptions,
    ) -> Result<String> {
        auth::login(&self.store, provider, tx, options).await
    }
    pub async fn turn(&self, input: String, image: Option<Vec<u8>>, tx: Sender) -> Result<String> {
        ensure!(
            self.has_model(),
            "No model selected. Choose a model before starting a turn."
        );
        let turn_id = id();
        let start = std::time::Instant::now();
        self.log(
            "INFO",
            &format!(
                "turn.start turn={turn_id} image={} manual_compaction={} version={}",
                image.is_some(),
                input == "/compact",
                env!("CARGO_PKG_VERSION")
            ),
        );
        let cancel = self.shared.interrupt.lock().unwrap().child_token();
        let t = Turn {
            app: self.clone(),
            tx,
            id: turn_id,
            progress: None,
            recording: Default::default(),
            checkpoint: Default::default(),
            evidence: Default::default(),
            images: Default::default(),
            guidance: Default::default(),
            cancel,
        };
        let result = tokio::select! {
            biased;
            _ = t.cancel.cancelled() => Err(anyhow::anyhow!("Interrupted")),
            result = self.run_turn(input, image, &t) => result,
        };
        let (level, event) = match &result {
            Ok(_) => ("INFO", "turn.complete".to_owned()),
            Err(e) => (
                "ERROR",
                format!("turn.failed reason={}", logging::failure(e)),
            ),
        };
        t.active().log(
            level,
            &format!("{event} elapsed_ms={}", start.elapsed().as_millis()),
        );
        result
    }
    async fn run_turn(&self, input: String, image: Option<Vec<u8>>, t: &Turn) -> Result<String> {
        let _cancel_on_drop = t.cancel.clone().drop_guard();
        let _lease = self.store.turn_lock(&self.session)?;
        let mut session = self.store.load_or_new(&self.session)?;
        let mut history = std::mem::take(&mut session.history);
        *self.shared.context_tokens.lock().unwrap() = session
            .context_tokens
            .filter(|_| session.model == self.model);
        if input == "/compact" {
            let model = providers::Model::new(t.clone())?;
            let summary = model
                .compact(
                    &mut history,
                    self.measure_context(None, 0, 0).available(0),
                    true,
                )
                .await?;
            session.history = history;
            session.context_tokens = None;
            self.store.save(&session)?;
            t.emit(Event::Context(self.context_usage(&session)));
            t.emit(Event::Text(summary.clone()));
            return Ok(summary);
        }
        let selected = if let Some(command) = input.strip_prefix("/agent ") {
            ensure!(image.is_none(), "Direct agent tasks only accept text");
            ensure!(
                !self
                    .settings
                    .disabled_tools
                    .iter()
                    .any(|n| n == "spawn_subagent"),
                "Subagents are disabled in Settings"
            );
            Some(self.store.invocation("agents", command)?)
        } else if let Some(command) = input.strip_prefix("/skill ") {
            Some(self.store.invocation("skills", command)?)
        } else if let Some(command) = input
            .strip_prefix('$')
            .filter(|v| !v.starts_with(char::is_whitespace))
        {
            self.store.invocation("skills", command).ok()
        } else {
            None
        };
        let mut guard = sessions::TurnGuard {
            turn: t,
            input: &input,
            history,
            saved: false,
        };
        let reply = if let Some((name, _, task)) = &selected
            && input.starts_with("/agent ")
        {
            let report =
                agents::delegate(t, "spawn_subagent", &json!({"name":name,"task":task})).await?;
            guard.history.push(Message::user(input.clone()));
            guard.history.push(Message::assistant(report.clone()));
            t.emit(Event::Text(report.clone()));
            report
        } else {
            let mut instructions = t.prompt();
            if let Some((name, entry, _)) = &selected {
                instructions += &format!(
                    "\nThe user selected skill {name}. It is already loaded from {}. Apply it to the task.\n{}",
                    entry.path.display(),
                    entry.text
                );
            }
            let msg = if let Some(bytes) = image {
                Message::user(format!("{input}\n[Clipboard {}]", t.attach(&bytes)?))
            } else {
                Message::user(input.clone())
            };
            t.run(&mut guard.history, msg, instructions, None).await?
        };
        t.recording
            .lock()
            .unwrap()
            .save(&mut session, input.clone());
        session.history = std::mem::take(&mut guard.history);
        session.context_tokens = *self.shared.context_tokens.lock().unwrap();
        session.transcript.push(("Ultron".into(), reply.clone()));
        session.model = t.active_model();
        self.store.save(&session)?;
        guard.saved = true;
        Ok(reply)
    }
}
fn clip(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.into()
    } else {
        format!("{}\n… truncated", &s[..s.floor_char_boundary(n)])
    }
}
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].into()
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
mod web;
