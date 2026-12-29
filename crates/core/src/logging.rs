//! Bounded metadata logs. No prompts, credentials, command strings or tool output.
use super::*;
use std::io::{Read, Seek, SeekFrom, Write};
static LOG: Mutex<()> = Mutex::new(());
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Logging {
    pub enabled: bool,
    pub level: String,
    pub max_file_size_mb: u64,
    pub backup_count: usize,
}
impl Default for Logging {
    fn default() -> Self {
        Self {
            enabled: true,
            level: "INFO".into(),
            max_file_size_mb: 5,
            backup_count: 3,
        }
    }
}
/// Only names and stable diagnostic categories belong in metadata. Never
/// pass a formatted provider error, tool arguments or user input to a logger.
pub(super) fn identifier(name: &str) -> String {
    if name.contains("://") || name.contains(['?', '@', '=']) || name.starts_with("sk-") {
        return "[redacted]".into();
    }
    name.chars()
        .take(120)
        .map(|c| {
            if c.is_alphanumeric() || ":_.-/".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(super) fn failure(error: &anyhow::Error) -> &'static str {
    let text = error.to_string().to_ascii_lowercase();
    if compaction::overflow(&text) {
        return "context_limit";
    }
    for (category, patterns) in [
        ("cancelled", &["interrupted", "cancelled"][..]),
        ("timeout", &["timed out", "timeout"]),
        (
            "credentials",
            &["401", "403", "login", "api_key", "sign in", "credential"],
        ),
        ("rate_limit", &["429", "rate limit"]),
        (
            "permission",
            &["declined", "permission", "outside workspace"],
        ),
        (
            "configuration",
            &[
                "unsupported",
                "unknown model",
                "unknown provider",
                "environment variable",
            ],
        ),
        ("http_rejection", &["rejected request", "bad request"]),
        ("connection", &["connect", "sending request"]),
        ("stream", &["stream", "incomplete response"]),
        ("budget", &["budget_exceeded", "stalled", "max turns"]),
    ] {
        if patterns.iter().any(|p| text.contains(p)) {
            return category;
        }
    }
    "other"
}

impl Turn {
    pub(super) fn log(&self, level: &str, event: &str) {
        self.app.log(level, &format!("{event} turn={}", self.id));
    }
}

impl Backend {
    pub fn logs(&self) -> Result<String> {
        self.filtered_logs("")
    }

    /// Newest first. Bound reads even on a profile with large log files.
    pub fn filtered_logs(&self, query: &str) -> Result<String> {
        let path = self.store.home.join("logs/ultron.log");
        let cfg = &self.settings.logging;
        let query = query.trim().to_ascii_lowercase();
        let mut lines = vec![];
        if path.exists() {
            let mut file = fs::File::open(&path)?;
            let start = file.metadata()?.len().saturating_sub(1024 * 1024);
            file.seek(SeekFrom::Start(start))?;
            let mut buf = Vec::new();
            file.take(1024 * 1024).read_to_end(&mut buf)?;
            let text = String::from_utf8_lossy(&buf);
            for line in text
                .lines()
                .skip(usize::from(start > 0))
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                if query.split_whitespace().all(|word| match word {
                    "session" => line.contains(&self.session),
                    "errors" => [" ERROR ", " WARNING ", " CRITICAL "]
                        .iter()
                        .any(|s| line.contains(s)),
                    _ => line.to_ascii_lowercase().contains(word),
                }) {
                    lines.push(line.to_owned());
                    if lines.len() == 250 {
                        break;
                    }
                }
            }
        }
        let header = format!(
            "{}\n{} · {} MB · {} backups · newest first · UTC",
            path.display(),
            if cfg.enabled { &cfg.level } else { "off" },
            cfg.max_file_size_mb,
            cfg.backup_count
        );
        if lines.is_empty() {
            lines.push("No matching events.".into());
        }
        Ok(format!("{header}\n\n{}", lines.join("\n")))
    }
    pub(crate) fn log(&self, level: &str, event: &str) {
        let cfg = &self.settings.logging;
        let rank = |s: &str| match s {
            "DEBUG" => 0,
            "INFO" => 1,
            "WARNING" => 2,
            "ERROR" => 3,
            "CRITICAL" => 4,
            _ => 1,
        };
        if !cfg.enabled || rank(level) < rank(&cfg.level) {
            return;
        }
        let _guard = LOG.lock().unwrap();
        let dir = self.store.home.join("logs");
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let path = dir.join("ultron.log");
        if path
            .metadata()
            .is_ok_and(|m| m.len() >= cfg.max_file_size_mb.clamp(1, 100) * 1048576)
        {
            let backup = |i: usize| {
                if i == 0 {
                    path.clone()
                } else {
                    dir.join(format!("ultron.log.{i}"))
                }
            };
            let count = cfg.backup_count.min(10);
            let _ = fs::remove_file(backup(count));
            for i in (1..=count).rev() {
                let _ = fs::rename(backup(i - 1), backup(i));
            }
        }
        let mut opts = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.create(true).append(true).open(path) {
            let now = time::OffsetDateTime::now_utc();
            let session = self
                .shared
                .parent_session
                .as_deref()
                .unwrap_or(&self.session);
            let agent = if self.shared.parent_session.is_some() {
                format!(" agent={}", self.session)
            } else {
                String::new()
            };
            let _ = writeln!(
                file,
                "{}T{:02}:{:02}:{:02}.{:03}Z {level} {} session={session}{agent} model={}",
                now.date(),
                now.hour(),
                now.minute(),
                now.second(),
                now.millisecond(),
                event.replace(char::is_control, " "),
                identifier(self.target())
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_provider::*;
    #[tokio::test]
    async fn diagnostics_are_scoped_timed_and_safe_even_in_debug() {
        let (_d, mut b, listener) = setup().await;
        b.settings.logging.level = "DEBUG".into();
        let (tx, _rx) = channel();
        let (result, _) = tokio::join!(
            b.turn("PRIVATE_PROMPT".into(), None, tx),
            respond(
                &listener,
                json!({"error":{"message":"invalid PRIVATE_RESPONSE"}}),
                400
            )
        );
        assert!(result.is_err());
        let log = b.filtered_logs("session").unwrap();
        assert!(
            log.contains("turn.failed")
                && log.contains("status=400")
                && log.contains("elapsed_ms=")
        );
        assert!(log.contains("context.check") && log.contains("model=ollama:test"));
        assert!(!log.contains("PRIVATE_") && !log.contains("http://"));
        let errors = b.filtered_logs("session errors").unwrap();
        assert!(errors.contains("turn.failed") && !errors.contains("context.check"));
        b.reset(None).unwrap();
        assert!(b.filtered_logs("session").unwrap().contains("No matching"));
        b.settings.logging.enabled = false;
        b.log("ERROR", "disabled_event");
        assert!(!b.logs().unwrap().contains("disabled_event"));
    }
    #[tokio::test]
    async fn rotation_respects_retention_and_severity() {
        let (_d, mut b, _) = setup().await;
        b.settings.logging.max_file_size_mb = 1;
        b.settings.logging.backup_count = 1;
        b.settings.logging.level = "WARNING".into();
        let dir = b.store.home.join("logs");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ultron.log");
        fs::write(&path, vec![b'x'; 1048576]).unwrap();
        b.log("INFO", "hidden");
        b.log("WARNING", "visible");
        assert_eq!(dir.join("ultron.log.1").metadata().unwrap().len(), 1048576);
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("Z WARNING visible") && !text.contains("hidden"));
    }
}
