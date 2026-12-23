mod clanker;
use super::*;
use rusqlite::{Connection, OpenFlags};
use std::io::{BufRead, BufReader};

fn workspace(v: &V) -> Option<&str> {
    ["cwd", "workingDirectory", "workspacePath", "workspaceRoot"]
        .iter()
        .find_map(|k| v[k].as_str())
        .or_else(|| {
            ["workspace", "data", "payload"]
                .iter()
                .filter_map(|k| v.get(k))
                .find_map(workspace)
        })
}
fn text(v: &V) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn add(s: &mut Session, role: &str, t: String) {
    if t.trim().is_empty()
        || t.starts_with("<environment_context>")
        || t.starts_with("# AGENTS.md instructions")
    {
        return;
    }
    let (name, msg) = match role {
        "user" | "user.message" | "user_message" => ("You", Message::user(t.clone())),
        "assistant" | "assistant.message" | "agent_message" => {
            ("Ultron", Message::assistant(t.clone()))
        }
        _ => return,
    };
    s.transcript.push((name.into(), t));
    s.history.push(msg)
}
fn db() -> Result<Connection> {
    let dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or(
            dirs::home_dir()
                .context("Missing home")?
                .join(".local/share"),
        );
    Ok(Connection::open_with_flags(
        dir.join("opencode/opencode.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
impl Store {
    pub fn imports(&self, source: &str) -> Result<Vec<(String, String)>> {
        if source == "clanker" {
            return clanker::list(self);
        }
        if source == "opencode" {
            let db = db()?;
            let mut stmt = db.prepare("SELECT id,title FROM session WHERE parent_id IS NULL AND directory=? ORDER BY time_updated DESC")?;
            return Ok(stmt
                .query_map([self.root.to_string_lossy()], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?);
        }
        let home = dirs::home_dir().context("Missing home")?;
        let (env, dir, folders) = match source {
            "codex" => (
                "CODEX_HOME",
                ".codex",
                vec!["sessions", "archived_sessions"],
            ),
            "claude" => ("CLAUDE_CONFIG_DIR", ".claude", vec!["projects"]),
            "copilot" => ("COPILOT_HOME", ".copilot", vec!["session-state"]),
            _ => bail!("Choose clanker, codex, claude, copilot or opencode"),
        };
        let base = std::env::var_os(env)
            .map(PathBuf::from)
            .unwrap_or(home.join(dir));
        let mut list = vec![];
        for folder in folders {
            for entry in ignore::WalkBuilder::new(base.join(folder))
                .standard_filters(false)
                .build()
                .flatten()
            {
                let p = entry.path();
                if !p.extension().is_some_and(|x| x == "jsonl")
                    || p.to_string_lossy().contains("/subagents/")
                {
                    continue;
                }
                let mut cwd = fs::read_to_string(p.with_file_name("workspace.yaml"))
                    .ok()
                    .and_then(|s| serde_yaml::from_str::<V>(&s).ok())
                    .and_then(|v| workspace(&v).map(String::from));
                if cwd.is_none()
                    && let Ok(f) = fs::File::open(p)
                {
                    cwd = BufReader::new(f)
                        .lines()
                        .take(12)
                        .map_while(Result::ok)
                        .filter_map(|line| serde_json::from_str::<V>(&line).ok())
                        .find_map(|v| workspace(&v).map(String::from))
                }
                if cwd.as_deref().map(Path::new) == Some(self.root.as_path()) {
                    list.push((
                        p.metadata()?.modified()?,
                        p.display().to_string(),
                        p.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                    ))
                }
            }
        }
        list.sort_by_key(|v| std::cmp::Reverse(v.0));
        Ok(list.into_iter().map(|(_, p, title)| (p, title)).collect())
    }
    pub fn import(&self, source: &str, key: &str) -> Result<Session> {
        if source == "clanker" {
            return clanker::import(self, key);
        }
        let mut s = Session {
            id: id(),
            ..Default::default()
        };
        if source == "opencode" {
            let db = db()?;
            let mut stmt = db.prepare("SELECT m.data,p.data FROM message m JOIN part p ON p.message_id=m.id JOIN session s ON s.id=m.session_id WHERE m.session_id=? AND s.directory=? ORDER BY m.time_created,m.id,p.time_created,p.id")?;
            let mut rows = stmt.query([key, &self.root.to_string_lossy()])?;
            while let Some(r) = rows.next()? {
                let m: V = serde_json::from_str(&r.get::<_, String>(0)?)?;
                let p: V = serde_json::from_str(&r.get::<_, String>(1)?)?;
                if p["type"] == "text" && p["synthetic"] != true {
                    add(&mut s, m["role"].as_str().unwrap_or(""), text(&p["text"]))
                }
            }
        } else {
            let mut events = Session::default();
            for line in BufReader::new(fs::File::open(key)?)
                .lines()
                .map_while(Result::ok)
            {
                let Ok(v) = serde_json::from_str::<V>(&line) else {
                    continue;
                };
                let kind = v["type"].as_str().or(v["event"].as_str()).unwrap_or("");
                let p = &v["payload"];
                match source {
                    "codex" if kind == "response_item" && p["type"] == "message" => add(
                        &mut s,
                        p["role"].as_str().unwrap_or(""),
                        text(&p["content"]),
                    ),
                    "codex" if kind == "event_msg" => add(
                        &mut events,
                        p["type"].as_str().unwrap_or(""),
                        text(&p["message"]),
                    ),
                    "claude" if v["isSidechain"] != true => {
                        add(&mut s, kind, text(&v["message"]["content"]))
                    }
                    "copilot" => add(
                        &mut s,
                        kind,
                        text(v["data"].get("content").unwrap_or(&v["data"]["message"])),
                    ),
                    _ => {}
                }
            }
            if s.history.is_empty() {
                s.history = events.history;
                s.transcript = events.transcript
            }
        }
        ensure!(!s.history.is_empty(), "No messages found");
        self.save(&s)?;
        Ok(s)
    }
}
