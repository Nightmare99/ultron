use super::*;
use portable_pty::{Child, CommandBuilder, PtySize};
use std::io::{Read, Write};
use std::process::{Command, Stdio};

pub(super) struct Job {
    child: Box<dyn Child + Sync>,
    stdin: Option<Box<dyn Write + Send>>,
    output: Arc<Mutex<Vec<u8>>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    _master: Option<Box<dyn portable_pty::MasterPty + Send>>,
    status: Option<u32>,
    label: String,
}
impl Drop for Job {
    fn drop(&mut self) {
        if self.status.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl Job {
    fn launch(root: &Path, command: &str, pty: bool, label: String) -> Result<Self> {
        let output = Arc::new(Mutex::new(Vec::new()));
        let capture = |mut reader: Box<dyn Read + Send>| {
            let data = output.clone();
            std::thread::spawn(move || {
                let mut chunk = [0; 4096];
                while let Ok(n) = reader.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let mut buf = data.lock().unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 65536 {
                        buf.drain(..16384);
                    }
                }
            })
        };
        let (shell, flag) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("bash", "-c")
        };
        let secrets = [
            "OPENAI_API_KEY",
            "AZURE_OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "ANTIGRAVITY_CLIENT_SECRET",
            "GITHUB_TOKEN",
            "GH_TOKEN",
        ];
        if pty {
            let pair = portable_pty::native_pty_system().openpty(PtySize {
                rows: 30,
                cols: 100,
                ..Default::default()
            })?;
            let mut cmd = CommandBuilder::new(shell);
            cmd.cwd(root);
            cmd.args([flag, command]);
            for k in secrets {
                cmd.env_remove(k);
            }
            let child = pair.slave.spawn_command(cmd)?;
            let stdin = Some(pair.master.take_writer()?);
            let readers = vec![capture(pair.master.try_clone_reader()?)];
            Ok(Self {
                child,
                stdin,
                readers,
                output,
                _master: Some(pair.master),
                status: None,
                label,
            })
        } else {
            let mut cmd = Command::new(shell);
            for k in secrets {
                cmd.env_remove(k);
            }
            let mut child = cmd
                .args([flag, command])
                .current_dir(root)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .stdin(Stdio::piped())
                .spawn()?;
            let readers = vec![
                capture(Box::new(child.stdout.take().unwrap())),
                capture(Box::new(child.stderr.take().unwrap())),
            ];
            let stdin = child
                .stdin
                .take()
                .map(|v| Box::new(v) as Box<dyn Write + Send>);
            Ok(Self {
                child: Box::new(child),
                stdin,
                output,
                readers,
                _master: None,
                status: None,
                label,
            })
        }
    }
    fn input(&mut self, data: &str) -> Result<()> {
        let w = self.stdin.as_mut().context("stdin closed")?;
        w.write_all(data.as_bytes())?;
        w.flush()?;
        Ok(())
    }
    fn poll(&mut self) -> Result<bool> {
        if self.status.is_none() {
            self.status = self.child.try_wait()?.map(|s| s.exit_code())
        }
        Ok(self.status.is_some() && self.readers.iter().all(|r| r.is_finished()))
    }
    fn report(&self) -> String {
        format!(
            "{} · {}\n{}",
            self.label,
            self.status
                .map(|s| format!("exit {s}"))
                .unwrap_or_else(|| "running".into()),
            String::from_utf8_lossy(&self.output.lock().unwrap())
        )
    }
}
// Defense in depth for obvious destructive commands, including in --yolo.
// A shell is not a security boundary.
fn check_command(command: &str, blocked: &[String]) -> Result<()> {
    let normalized = command.to_lowercase();
    let guard = regex::Regex::new(
        r"(?x)(?:^|[;&|\s])(?:mkfs(?:\.\w+)?\b|rm\s+(-\w+\s+)+/\*?(?:\s|$)|dd\s+[^;]*of=/dev/|chmod\s+-r\s+777\s+/(?:\s|$))|>\s*/dev/(?:sd|disk|nvme)|:\(\)\s*\{\s*:\s*\|\s*:",
    )?;
    ensure!(
        !guard.is_match(&normalized)
            && !blocked
                .iter()
                .any(|s| normalized.contains(&s.to_lowercase())),
        "Blocked shell command"
    );
    Ok(())
}

pub async fn execute(turn: &Turn, name: &str, a: &V) -> Result<String> {
    let jobs = &turn.app.shared.jobs;
    let start = std::time::Instant::now();
    let limit = Duration::from_secs(a["timeout"].as_u64().unwrap_or(120).min(3600));
    if matches!(name, "execute_shell" | "bash_background") {
        let cmd = a["command"].as_str().context("Missing command")?;
        check_command(cmd, &turn.app.settings.blocked_commands)?;
        if !turn.app.yolo {
            turn.ask(
                format!(
                    "Run in {}?\n{cmd}\n{}",
                    turn.app.store.root.display(),
                    a["input"].as_str().unwrap_or("")
                ),
                true,
            )
            .await?;
        }
        let pty = a["pty"] == true;
        let mut job = Job::launch(
            &turn.app.store.root,
            cmd,
            pty,
            a["name"].as_str().unwrap_or(cmd).into(),
        )?;
        if let Some(input) = a["input"].as_str() {
            job.input(input)?
        }
        if name == "bash_background" {
            let key = id();
            jobs.lock().unwrap().insert(key.clone(), job);
            return Ok(format!("job_id: {key}"));
        }
        if !pty {
            job.stdin.take();
        }
        while !job.poll()? {
            if start.elapsed() >= limit {
                bail!("Timeout\n{}", job.report())
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        return Ok(job.report());
    }
    let key = a["job_id"].as_str().context("Missing job_id")?;
    if name == "bash_input" && !turn.app.yolo {
        turn.ask(format!("Send to {key}?\n{}", a["input"]), true)
            .await?;
    }
    loop {
        {
            let mut map = jobs.lock().unwrap();
            let job = map.get_mut(key).context("Unknown job")?;
            if name == "bash_input" {
                let data = a["input"].as_str().context("Missing input")?;

                job.input(data)?;
            }
            if name == "bash_kill" {
                job.child.kill()?;
            }
            if job.poll()? || name != "bash_wait" || start.elapsed() >= limit {
                return Ok(job.report());
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guard_also_applies_to_unattended_shell() {
        assert!(check_command("rm -rf /", &[]).is_err());
        assert!(check_command("echo ok; mkfs.ext4 disk", &[]).is_err());
        assert!(check_command("git push", &["push".into()]).is_err());
        assert!(check_command("cargo test", &[]).is_ok());
    }
}
