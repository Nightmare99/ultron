//! Conversations and input history belong to the profile. File changes and
//! workspace memory keep their original workspace scope.
use super::*;
use std::fs::File;

#[derive(Deserialize, Default)]
struct Summary {
    id: String,
    #[serde(default)]
    name: String,
    updated: u64,
}

fn normalized(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Display-only entries. Never replay these into the model or dispatch them as tools.
#[derive(Debug, Serialize, Deserialize)]
pub enum Activity {
    Message(String, String),
    Tool(String, String),
    Result(String, String),
    Notification(Level, String),
    FileChange(FileUpdate),
    Compacted {
        summarized: usize,
        kept: usize,
    },
    /// A failed or cancelled turn. Tool evidence belongs to model history.
    Interrupted,
}

const RECOVERY_HEADER: &str = "Turn interrupted or failed. Check the workspace before continuing.";

// Older versions copied the model's entire recovery message into the visible
// transcript. Match the generated header and first evidence line only. Tool
// snippets may span multiple lines or start halfway through an exchange.
fn recovery_message(body: &str) -> bool {
    let Some((header, notes)) = body.split_once('\n') else {
        return body == RECOVERY_HEADER;
    };
    header == RECOVERY_HEADER
        && [
            "Started ",
            "Returned ",
            "Created ",
            "Updated ",
            "Appended ",
            "Unchanged ",
            "Preview ",
        ]
        .iter()
        .any(|prefix| notes.starts_with(prefix))
}

/// Anchor intermediate entries to the next user or assistant message. This
/// survives compaction without copying provider history, hidden tool arguments,
/// credentials from login notices or ephemeral reasoning into the display log.
#[derive(Default)]
pub(super) struct Recording {
    // The last model to start an inference, independent of a pending selection.
    pub model: Option<String>,
    pub followups: Vec<String>,
    // Consumed follow-ups already present in the model checkpoint.
    pub committed: usize,
    entries: Vec<(usize, Activity)>,
    text: String,
}
impl Recording {
    pub fn record(&mut self, event: &Event) {
        // A tool boundary ends intermediate prose. Leave the final
        // streaming buffer out: Rig saves that answer in transcript.
        if !self.text.is_empty()
            && matches!(
                event,
                Event::Tool(..)
                    | Event::Question { .. }
                    | Event::Notification(..)
                    | Event::FollowUp(..)
                    | Event::Compaction(Compaction::Finished { .. })
            )
        {
            self.entries.push((
                self.followups.len(),
                Activity::Message("Ultron".into(), std::mem::take(&mut self.text)),
            ));
        }
        let entry = match event {
            Event::Text(delta) => {
                self.text.push_str(delta);
                return;
            }
            Event::FollowUp(msg) => {
                self.followups.push(msg.clone());
                return;
            }
            Event::Tool(name, args) if !name.starts_with("todo_") => {
                Activity::Tool(name.clone(), clip(args, 65536))
            }
            Event::Notification(level, body) => Activity::Notification(*level, clip(body, 65536)),
            Event::Compaction(Compaction::Finished { summarized, kept }) => Activity::Compacted {
                summarized: *summarized,
                kept: *kept,
            },
            Event::Result(name, body) if !name.starts_with("todo_") => {
                Activity::Result(name.clone(), clip(body, 68 * 1024))
            }
            Event::FileChange(update) => Activity::FileChange(update.clone()),
            _ => return,
        };
        self.entries.push((self.followups.len(), entry));
    }

    pub fn save(&mut self, session: &mut Session, input: String) {
        session.transcript.push(("You".into(), input));
        let base = session.transcript.len();
        session
            .activity
            .extend(self.entries.drain(..).map(|(i, entry)| (base + i, entry)));
        session.transcript.extend(
            self.followups
                .iter()
                .cloned()
                .map(|msg| ("You".into(), msg)),
        );
    }
}

impl Session {
    /// Merge the saved messages and display entries in delivery order. Older
    /// sessions and imported conversations have only their original messages.
    pub fn into_activity(self) -> impl Iterator<Item = Activity> {
        let mut messages = self.transcript.into_iter();
        let mut extra = self.activity.into_iter().peekable();
        let mut index = 0;
        std::iter::from_fn(move || {
            if extra.peek().is_some_and(|(at, _)| *at <= index) {
                return extra.next().map(|(_, item)| item);
            }
            let (name, text) = messages.next()?;
            index += 1;
            if name == "Ultron" && recovery_message(&text) {
                return Some(Activity::Interrupted);
            }
            Some(Activity::Message(name, text))
        })
    }

    /// Use the same title in an import picker and on first save. Leave room
    /// for a numeric suffix if another conversation already has this name.
    pub(super) fn suggested_name(&self) -> String {
        let (title, limit) = if self.name.trim().is_empty() {
            let prompt = self
                .transcript
                .iter()
                .find(|(role, _)| role == "You")
                .map(|(_, text)| text.as_str())
                .unwrap_or_default();
            (prompt, 48)
        } else {
            (self.name.as_str(), 72)
        };
        let title: String = normalized(title)
            .chars()
            .filter(|c| !c.is_control())
            .take(limit)
            .collect();
        let title = title.trim();
        if title.is_empty() || (title.len() == 12 && title.bytes().all(|b| b.is_ascii_hexdigit())) {
            "Conversation".into()
        } else {
            title.into()
        }
    }
}

// A concurrently spawned process can briefly inherit a file descriptor.
// Unlock explicitly instead of relying on the last descriptor closing.
pub(super) struct Lease(File);
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Store {
    pub(super) fn turn_lock(&self, key: &str) -> Result<Lease> {
        valid(key)?;
        let dir = self.home.join("locks");
        fs::create_dir_all(&dir)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(key))?;
        file.try_lock()
            .context("This conversation is busy in another window")?;
        Ok(Lease(file))
    }
    pub(super) fn profile_lock(&self) -> Result<Lease> {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.home.join(".history.lock"))?;
        file.lock()?;
        Ok(Lease(file))
    }
    fn session_path(&self, key: &str) -> Result<PathBuf> {
        valid(key)?;
        Ok(self.home.join("sessions").join(format!("{key}.json")))
    }
    pub(super) fn prepare_sessions(&self) -> Result<()> {
        let dir = self.home.join("sessions");
        fs::create_dir_all(&dir)?;
        // Preserve old files for rollback and never overwrite a newer global copy.
        for workspace in fs::read_dir(self.home.join("workspaces"))?.flatten() {
            if !workspace.file_type()?.is_dir() {
                continue;
            }
            let old = workspace.path().join("sessions");
            if old.is_symlink() {
                continue;
            }
            let Ok(files) = fs::read_dir(old) else {
                continue;
            };
            for file in files.flatten() {
                let path = file.path();
                if !file.file_type()?.is_file()
                    || path.extension().is_none_or(|e| e != "json")
                    || dir.join(file.file_name()).exists()
                {
                    continue;
                }
                let Ok(s) = read::<Session>(&path) else {
                    continue;
                };
                if path.file_stem() != Some(std::ffi::OsStr::new(&s.id)) || valid(&s.id).is_err() {
                    continue;
                }
                let _lock = self.profile_lock()?;
                if !self.session_path(&s.id)?.exists() {
                    self.persist(&s, None, true)?;
                }
            }
        }
        Ok(())
    }

    fn summaries(&self) -> Result<Vec<Summary>> {
        let mut list = vec![];
        for f in fs::read_dir(self.home.join("sessions"))?.flatten() {
            let path = f.path();
            if f.file_type()?.is_file()
                && path.extension().is_some_and(|e| e == "json")
                && let Ok(s) = read::<Summary>(&path)
                && valid(&s.id).is_ok()
                && self.session_path(&s.id)? == path
            {
                list.push(s);
            }
        }
        list.sort_by(|a, b| b.updated.cmp(&a.updated).then(a.name.cmp(&b.name)));
        Ok(list)
    }
    pub fn session(&self, key: &str) -> Result<Session> {
        let path = if let Ok(p) = self.session_path(key)
            && p.is_file()
        {
            p
        } else {
            let lookup = normalized(key).to_lowercase();
            let s = self
                .summaries()?
                .into_iter()
                .find(|s| s.name.to_lowercase() == lookup)
                .context("No conversation with that name or ID")?;
            self.session_path(&s.id)?
        };
        let session: Session = read(&path)?;
        ensure!(
            self.session_path(&session.id)? == path,
            "Invalid session ID"
        );
        Ok(session)
    }
    pub fn load_or_new(&self, key: &str) -> Result<Session> {
        let mut s: Session = read(&self.session_path(key)?)?;
        s.id = key.to_string();
        Ok(s)
    }
    fn persist(&self, s: &Session, new_name: Option<&str>, migration: bool) -> Result<String> {
        let path = self.session_path(&s.id)?;
        let current = read::<Summary>(&path)?;
        let mut name = current.name;
        if new_name.is_some() || name.is_empty() {
            let others = self.summaries()?;
            let taken = |n: &str| {
                others
                    .iter()
                    .any(|other| other.id != s.id && other.name.to_lowercase() == n.to_lowercase())
            };
            if let Some(request) = new_name {
                name = normalized(request);
                ensure!(
                    !name.is_empty()
                        && name.chars().count() <= 80
                        && !name.chars().any(char::is_control),
                    "Use a name of 1–80 printable characters"
                );
                ensure!(
                    !(name.len() == 12 && name.bytes().all(|b| b.is_ascii_hexdigit())),
                    "Use a name distinct from a session ID"
                );
                ensure!(
                    !taken(&name),
                    "A conversation named “{name}” already exists"
                );
            } else {
                let base = s.suggested_name();
                name = base.clone();
                let mut i = 2;
                while taken(&name) {
                    name = format!("{base} ({i})");
                    i += 1;
                }
            }
        }
        let mut v = serde_json::to_value(s)?;
        v["name"] = json!(name);
        if !migration {
            v["updated"] = json!(now());
        }
        write(&path, &v)?;
        Ok(name)
    }
    pub fn save(&self, s: &Session) -> Result<()> {
        let _lock = self.profile_lock()?;
        self.persist(s, None, false)?;
        Ok(())
    }
    /// Copy the durable transcript and model history, including compaction,
    /// under a fresh ID. Workspace changes and live approvals are not cloned.
    pub fn fork(&self, source_id: &str, name: Option<&str>) -> Result<Session> {
        let _turn = self.turn_lock(source_id)?;
        let _profile = self.profile_lock()?;
        let mut copy = self.load_or_new(source_id)?;
        ensure!(
            !copy.history.is_empty() || !copy.transcript.is_empty(),
            "Send a message before forking this conversation"
        );
        copy.id = id();
        ensure!(
            !self.session_path(&copy.id)?.try_exists()?,
            "Conversation ID already taken"
        );
        copy.name = format!("Fork of {}", copy.name);
        self.persist(&copy, name, false)?;
        self.session(&copy.id)
    }
    pub fn rename(&self, key: &str, name: &str) -> Result<String> {
        let _lock = self.profile_lock()?;
        let s = if key.len() == 12 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            self.load_or_new(key)?
        } else {
            self.session(key)?
        };
        self.persist(&s, Some(name), false)
    }
    pub fn sessions(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .summaries()?
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect())
    }
    pub fn command_history(&self) -> Result<Vec<String>> {
        read(&self.home.join("history.json"))
    }
    pub fn remember_command(&self, text: &str) -> Result<()> {
        if text.trim().is_empty() || text.len() > 128 * 1024 {
            return Ok(());
        }
        let _lock = self.profile_lock()?;
        let mut list = self.command_history()?;
        if list.last().is_none_or(|v| v != text) {
            list.push(text.into());
            list.drain(..list.len().saturating_sub(1000));
            write(&self.home.join("history.json"), &list)?;
        }
        Ok(())
    }
}

/// Own Rig's live history until it has been durably saved. A dropped provider
/// request must preserve tool results even when no final answer was produced.
pub(super) struct TurnGuard<'a> {
    pub turn: &'a Turn,
    pub input: &'a str,
    pub history: Vec<Message>,
    pub saved: bool,
}
impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        if self.saved {
            return;
        }
        let t = self.turn;
        t.cancel.cancel();
        let b = &t.app;
        if let Ok(mut jobs) = b.shared.jobs.lock() {
            jobs.retain(|_, j| j.lock().unwrap().owner != t.id);
        }
        let notice = match self.recover() {
            Ok(progress) => {
                t.active().log("WARNING", "turn.recovery_saved");
                // First-request validation errors may leave only the user's
                // prompt. Don't claim that the agent has done any work.
                if !progress {
                    return;
                }
                "Progress saved. Send `continue` to resume."
            }
            Err(_) => {
                t.active().log("ERROR", "turn.recovery_failed");
                "Could not save this turn. Check the workspace before continuing."
            }
        };
        let _ = t.tx.send(Event::Notice(notice.into()));
    }
}
impl TurnGuard<'_> {
    fn recover(&mut self) -> Result<bool> {
        let t = self.turn;
        let b = &t.app;
        let mut session = b.store.load_or_new(&b.session)?;
        // Rig appends the prompt and each completed tool batch to our vector.
        // Apply the latest compacted prefix and previously delivered follow-ups
        // exactly as on success. System guidance and preview images are wire-only.
        let mut history = std::mem::take(&mut self.history);
        let mut progress = history.len() > session.history.len() + 1;
        if history.len() > session.history.len() {
            t.checkpoint.lock().unwrap().apply(&mut history);
            // Rig appends one assistant message before executing a batch and
            // one user message with ALL the results afterwards. A cancellation
            // between those writes leaves an invalid, unpaired tool call.
            if matches!(history.last(),Some(Message::Assistant {content,..}) if content.iter().any(|c| matches!(c, AssistantContent::ToolCall(_))))
            {
                history.pop();
            }
            session.history = history;
        } else {
            session.history.push(Message::user(self.input));
        }
        let mut interrupted = RECOVERY_HEADER.to_owned();
        if let Ok(notes) = t.evidence.lock() {
            for line in notes.iter().rev().take(32).rev() {
                interrupted.push('\n');
                interrupted.push_str(line);
            }
        }
        if let Ok(mut recording) = t.recording.lock() {
            progress |= !recording.entries.is_empty()
                || !recording.text.is_empty()
                || !recording.followups.is_empty();
            session.history.extend(
                recording.followups[recording.committed..]
                    .iter()
                    .cloned()
                    .map(Message::user),
            );
            if !recording.text.is_empty() {
                // Only visible prose from the unfinished answer. Never append
                // provider thinking, incomplete tool arguments or auth notices.
                let partial = std::mem::take(&mut recording.text);
                interrupted = format!("{partial}\n\n{interrupted}");
                let position = recording.followups.len();
                recording
                    .entries
                    .push((position, Activity::Message("Ultron".into(), partial)));
            }
            recording.save(&mut session, self.input.to_owned());
        }
        session.history.push(Message::assistant(interrupted));
        session.context_tokens = None;
        session
            .transcript
            .push(("Ultron".into(), RECOVERY_HEADER.into()));
        session.model = t.active_model();
        b.store.save(&session)?;
        Ok(progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_filter_is_scoped_to_system_generated_assistant_records() {
        let legacy = format!(
            "{RECOVERY_HEADER}\nReturned bash_wait status · exit 0\nStarted execute_shell cat <<'EOF'\n*example*\n… truncated"
        );
        let prose = format!("{RECOVERY_HEADER}\nHere is how to resume.");
        let session = Session {
            transcript: vec![
                ("You".into(), legacy.clone()),
                ("Ultron".into(), legacy.clone()),
                (
                    "Ultron".into(),
                    format!("{RECOVERY_HEADER}\nUpdated foo  +2 -1"),
                ),
                ("Ultron".into(), prose.clone()),
                ("Ultron".into(), "Started execute_shell demo".into()),
            ],
            ..Default::default()
        };
        let items = session.into_activity().collect::<Vec<_>>();
        assert!(matches!(&items[..], [
            Activity::Message(_, prompt), Activity::Interrupted, Activity::Interrupted,
            Activity::Message(_, answer), Activity::Message(_, example)
        ] if prompt == &legacy && answer == &prose && example == "Started execute_shell demo"));
    }

    #[test]
    fn sessions_move_to_profile_without_losing_names_or_workspace_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("profile");
        let store = Store::new(dir.path().into(), home.clone()).unwrap();
        let mut s = Session {
            id: id(),
            updated: 12,
            transcript: vec![("You".into(), "Build it".into())],
            ..Default::default()
        };
        write(
            &store
                .workspace
                .join("sessions")
                .join(format!("{}.json", s.id)),
            &s,
        )
        .unwrap();
        let other = dir.path().join("second");
        fs::create_dir(&other).unwrap();
        let b = Store::new(other.clone(), home.clone()).unwrap();
        assert_eq!(b.session("Build it").unwrap().updated, 12);
        assert_ne!(b.workspace, store.workspace);
        assert_eq!(b.rename(&s.id, "  Demo   λ ").unwrap(), "Demo λ");
        store.save(&s).unwrap();
        assert_eq!(store.session("DEMO λ").unwrap().id, s.id);
        s.id = id();
        store.save(&s).unwrap();
        assert!(b.rename(&s.id, "demo λ").is_err());
        assert!(b.rename(&s.id, " ").is_err());
        b.rename(&s.id, "../my session").unwrap();
        assert!(
            home.join("sessions")
                .join(format!("{}.json", s.id))
                .is_file()
        );
        assert!(fs::read_dir(other).unwrap().next().is_none());
        assert_eq!(b.sessions().unwrap().len(), 2);
    }
    #[test]
    fn fork_keeps_compacted_history_and_never_overwrites_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into(), dir.path().join("profile")).unwrap();
        let source = Session {
            id: id(),
            name: "Parser".into(),
            model: "ollama:test".into(),
            context_tokens: Some(234),
            transcript: vec![
                ("You".into(), "Original prompt".into()),
                ("Ultron".into(), "Reply".into()),
            ],
            history: vec![Message::user("Compacted context")],
            ..Default::default()
        };
        assert!(store.fork(&source.id, None).is_err());
        store.save(&source).unwrap();
        let file = store.session_path(&source.id).unwrap();
        let before = fs::read(&file).unwrap();
        let lease = store.turn_lock(&source.id).unwrap();
        assert!(store.fork(&source.id, None).is_err());
        drop(lease);
        assert!(store.fork(&source.id, Some("parser")).is_err());
        assert_eq!(store.sessions().unwrap().len(), 1);
        let mut fork = store.fork(&source.id, None).unwrap();
        assert_ne!(fork.id, source.id);
        assert_eq!(fork.name, "Fork of Parser");
        assert_eq!(fork.transcript, source.transcript);
        assert_eq!(json!(fork.history), json!(source.history));
        assert_eq!(fork.model, source.model);
        assert_eq!(fork.context_tokens, Some(234));
        fork.transcript
            .push(("You".into(), "Different direction".into()));
        fork.history.push(Message::user("Different direction"));
        store.save(&fork).unwrap();
        assert_eq!(store.session(&fork.name).unwrap().history.len(), 2);
        assert_eq!(
            store.fork(&source.id, None).unwrap().name,
            "Fork of Parser (2)"
        );
        assert_eq!(
            store.fork(&source.id, Some("Plan B")).unwrap().name,
            "Plan B"
        );
        assert_eq!(fs::read(file).unwrap(), before);
    }
    #[test]
    fn history_survives_restart_and_coalesces_adjacent_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Store::new(dir.path().into(), dir.path().join("profile")).unwrap();
        for cmd in ["/theme", "/theme", "multiline\n💡"] {
            open().remember_command(cmd).unwrap()
        }
        assert_eq!(
            open().command_history().unwrap(),
            vec!["/theme", "multiline\n💡"]
        );
    }
}
