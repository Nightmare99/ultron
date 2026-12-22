//! Bounded metadata logs. No prompts, credentials, command strings or tool output.
use super::*;
use std::io::Write;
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
impl Backend {
    pub fn logs(&self) -> Result<String> {
        let path = self.store.home.join("logs/ultron.log");
        let cfg = &self.settings.logging;
        let tail = if path.exists() {
            let s = fs::read_to_string(&path)?;
            let mut lines = s.lines().rev().take(250).collect::<Vec<_>>();
            lines.reverse();
            lines.join("\n")
        } else {
            String::new()
        };
        Ok(format!(
            "{}\n{} · {} MB · {} backups\n\n{}",
            path.display(),
            if cfg.enabled { &cfg.level } else { "off" },
            cfg.max_file_size_mb,
            cfg.backup_count,
            tail
        ))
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
            let _ = writeln!(
                file,
                "{}  {}  {}  {}",
                now(),
                self.session,
                level,
                event.replace(['\r', '\n'], " ")
            );
        }
    }
}
