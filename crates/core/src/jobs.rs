use super::*;
use portable_pty::{Child, CommandBuilder, PtySize};
use std::io::{Read, Seek, SeekFrom, Write};
use std::process::{Command, Stdio};

#[derive(Default)]
struct Capture {
    tail: Vec<u8>,
    total: u64,
    log: Option<fs::File>,
}

impl Capture {
    fn append(&mut self, chunk: &[u8]) {
        if let Some(log) = &mut self.log
            && log.write_all(chunk).is_err()
        {
            self.log = None;
        }
        self.total += chunk.len() as u64;
        self.tail.extend_from_slice(chunk);
        if self.tail.len() > 65536 {
            self.tail.drain(..16384);
        }
    }
    fn read(&mut self, offset: Option<u64>, lines: Option<u64>) -> Result<(u64, String)> {
        // Leave room for UTF-8 replacement characters and the status header.
        const PAGE: usize = 15000;
        let mut buf;
        let (bytes, start) = if let Some(offset) = offset {
            let start = offset.min(self.total);
            let log = self.log.as_mut().context("Background log unavailable")?;
            log.seek(SeekFrom::Start(start))?;
            buf = vec![0; PAGE.min((self.total - start) as usize)];
            let result = log.read_exact(&mut buf);
            log.seek(SeekFrom::End(0))?;
            result?;
            (buf.as_slice(), start)
        } else {
            let n = PAGE.min(self.tail.len());
            (&self.tail[self.tail.len() - n..], self.total - n as u64)
        };
        let n = match std::str::from_utf8(bytes) {
            Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => e.valid_up_to(),
            _ => bytes.len(),
        };
        let body = String::from_utf8_lossy(&bytes[..n]);
        let body = if let Some(lines) = lines {
            let skip = body.lines().count().saturating_sub(lines as usize);
            body.lines().skip(skip).collect::<Vec<_>>().join("\n")
        } else {
            body.into_owned()
        };
        Ok((start + n as u64, body))
    }
}

type Input = Arc<Mutex<Box<dyn Write + Send>>>;

// Pipe writes can block indefinitely when a program stops reading stdin.
// Never hold the session jobs lock or occupy an async worker during a write.
async fn write_input(stdin: Option<Input>, data: String) -> Result<()> {
    let stdin = stdin.context("stdin closed")?;
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut w = stdin.lock().unwrap();
        w.write_all(data.as_bytes())?;
        w.flush()?;
        Ok(())
    })
    .await?
}

pub(super) struct Job {
    pub owner: String,
    child: Box<dyn Child + Sync>,
    stdin: Option<Input>,
    output: Arc<Mutex<Capture>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    _master: Option<Box<dyn portable_pty::MasterPty + Send>>,
    status: Option<u32>,
    stop_requested: bool,
    label: String,
}
impl Drop for Job {
    fn drop(&mut self) {
        if self.status.is_none() || self.readers.iter().any(|r| !r.is_finished()) {
            self.terminate();
            let _ = self.child.wait();
        }
    }
}
// Only call this for children started in their own process group.
pub(super) fn terminate_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.filter(|p| *p > 1 && *p <= i32::MAX as u32) {
        use nix::{
            sys::signal::{Signal, killpg},
            unistd::Pid,
        };
        let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGKILL);
    }
    #[cfg(windows)]
    if let Some(pid) = pid.filter(|p| *p > 1) {
        let _ = Command::new("taskkill.exe")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Job {
    fn terminate(&mut self) {
        self.stop_requested = true;
        terminate_group(self.child.process_id());
        let _ = self.child.kill();
    }
    fn launch(
        root: &Path,
        command: &str,
        pty: bool,
        label: String,
        background: bool,
    ) -> Result<Self> {
        let output = Arc::new(Mutex::new(Capture {
            log: background.then(tempfile::tempfile).transpose()?,
            ..Default::default()
        }));
        let capture = |mut reader: Box<dyn Read + Send>| {
            let data = output.clone();
            std::thread::spawn(move || {
                let mut chunk = [0; 4096];
                while let Ok(n) = reader.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    data.lock().unwrap().append(&chunk[..n]);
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
            let stdin = Some(Arc::new(Mutex::new(pair.master.take_writer()?)));
            let readers = vec![capture(pair.master.try_clone_reader()?)];
            Ok(Self {
                owner: String::new(),
                child,
                stdin,
                readers,
                output,
                _master: Some(pair.master),
                status: None,
                stop_requested: false,
                label,
            })
        } else {
            let mut cmd = Command::new(shell);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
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
                .map(|v| Arc::new(Mutex::new(Box::new(v) as Box<dyn Write + Send>)));
            Ok(Self {
                owner: String::new(),
                child: Box::new(child),
                stdin,
                output,
                readers,
                _master: None,
                status: None,
                stop_requested: false,
                label,
            })
        }
    }
    pub(super) fn interrupt(&mut self) -> bool {
        if self.poll().unwrap_or(false) || self.stop_requested {
            return false;
        }
        self.terminate();
        true
    }
    fn poll(&mut self) -> Result<bool> {
        if self.status.is_none() {
            self.status = self.child.try_wait()?.map(|s| s.exit_code())
        }
        Ok(self.status.is_some() && self.readers.iter().all(|r| r.is_finished()))
    }
    fn status_line(&self) -> String {
        let state = match (self.status, self.stop_requested) {
            (Some(code), true) => format!("stopped · exit {code}"),
            (None, true) => "stopping".into(),
            (Some(code), false) => format!("exit {code}"),
            (None, false) => "running".into(),
        };
        format!("{}{state}", report_prefix(&self.label))
    }
    fn status_report(&self, id: &str) -> String {
        format!(
            "{id} · {} · {} bytes",
            self.status_line(),
            self.output.lock().unwrap().total
        )
    }
    fn report(&self) -> String {
        format!(
            "{}\n{}",
            self.status_line(),
            String::from_utf8_lossy(&self.output.lock().unwrap().tail)
        )
    }
}

pub(super) fn report_prefix(label: &str) -> String {
    format!("{} · ", clip(label, 512))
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

    let seconds = a["timeout"]
        .as_f64()
        .unwrap_or(if name == "bash_wait" { 300. } else { 120. });
    let limit = Duration::from_secs_f64(seconds.clamp(0., 3600.));
    if name == "bash_status" && a["job_id"].is_null() {
        let mut lines = vec![];
        for (id, job) in jobs.lock().unwrap().iter_mut() {
            job.poll()?;
            lines.push(job.status_report(id));
        }
        return Ok(if lines.is_empty() {
            "No background jobs".into()
        } else {
            lines.join("\n")
        });
    }
    if matches!(name, "execute_shell" | "bash_background") {
        let cmd = a["command"].as_str().context("Missing command")?;
        let mut blocked = turn.app.settings.blocked_commands.clone();
        for path in [
            turn.app.store.home.join("blacklist"),
            turn.app.store.root.join(".ultron/blacklist"),
            turn.app.store.root.join(".clanker/blacklist"),
        ] {
            if path.is_file() {
                let entries = fs::read_to_string(path)?;
                blocked.extend(
                    entries
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with('#'))
                        .map(String::from),
                );
            }
        }
        check_command(cmd, &blocked)?;
        if !turn.app.shell_approved() {
            turn.question(
                format!(
                    "Run in {}?\n{cmd}\n{}",
                    turn.app.store.root.display(),
                    a["input"].as_str().unwrap_or("")
                ),
                true,
                Some(Choices {
                    options: vec![
                        "No".into(),
                        "Yes".into(),
                        "Allow shell for this session".into(),
                    ],
                    multi_select: false,
                    allow_other: false,
                    allow_cancel: true,
                }),
            )
            .await?;
        }
        let pty = a["pty"] == true;
        let start = std::time::Instant::now();
        let mut job = Job::launch(
            &turn.app.store.root,
            cmd,
            pty,
            a["name"].as_str().unwrap_or(cmd).into(),
            name == "bash_background",
        )?;
        if let Some(input) = a["input"].as_str() {
            write_input(job.stdin.clone(), input.to_owned()).await?
        }
        if name == "bash_background" {
            let key = id();
            job.owner = turn.id.clone();
            {
                let mut jobs = jobs.lock().unwrap();
                ensure!(!turn.cancel.is_cancelled(), "Interrupted");
                jobs.insert(key.clone(), job);
            }
            if a["timeout"].is_number() {
                let shared = Arc::downgrade(&turn.app.shared);
                let name = key.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(limit).await;
                    if let Some(shared) = shared.upgrade()
                        && let Some(job) = shared.jobs.lock().unwrap().get_mut(&name)
                        && matches!(job.poll(), Ok(false))
                        && job.status.is_none()
                    {
                        job.terminate()
                    }
                });
            }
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
    let mut input = String::new();
    if name == "bash_input" {
        let legacy = a["input"].is_null();
        input.push_str(
            a[if legacy { "text" } else { "input" }]
                .as_str()
                .context("Missing input")?,
        );
        input.push_str(a["end"].as_str().unwrap_or(if legacy { "\n" } else { "" }));
        if !turn.app.shell_approved() {
            turn.ask(format!("Send to {key}?\n{input:?}"), true).await?;
        }
        let stdin = {
            let mut map = jobs.lock().unwrap();
            let job = map.get_mut(key).context("Unknown job")?;
            job.poll()?;
            ensure!(job.status.is_none(), "Job already finished");
            job.stdin.clone()
        };
        let bytes = input.len();
        write_input(stdin, input).await?;
        let map = jobs.lock().unwrap();
        let job = map.get(key).context("Unknown job")?;
        return Ok(format!("Sent {bytes} bytes · {}", job.status_report(key)));
    }
    let start = std::time::Instant::now();
    loop {
        {
            let mut map = jobs.lock().unwrap();
            let job = map.get_mut(key).context("Unknown job")?;
            job.poll()?;
            if name == "bash_status" {
                return Ok(job.status_report(key));
            }
            if name == "bash_output" {
                let mut output = job.output.lock().unwrap();
                let (next, body) = output.read(a["since_byte"].as_u64(), a["tail"].as_u64())?;
                return Ok(format!(
                    "[{key} {} · {} bytes · next_byte={next}]\n{body}",
                    job.status_line(),
                    output.total
                ));
            }
            if name == "bash_kill" {
                if job.status.is_some() || start.elapsed() >= Duration::from_secs(2) {
                    return Ok(job.status_report(key));
                }
                if !job.stop_requested {
                    job.terminate();
                }
            } else if job.poll()? || name != "bash_wait" || start.elapsed() >= limit {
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
    fn incremental_reads_survive_eviction_and_resume_at_character_boundaries() {
        let mut c = Capture {
            log: Some(tempfile::tempfile().unwrap()),
            ..Default::default()
        };
        c.append(&vec![b'a'; 14999]);
        c.append("文".as_bytes());
        for _ in 0..20 {
            c.append(&[b'X'; 4096]);
        }
        let (next, page) = c.read(Some(0), None).unwrap();
        assert_eq!(page.len(), 14999);
        assert!(c.read(Some(next), None).unwrap().1.starts_with('文'));
        let mark = c.total;
        c.append(b"\nlast\n");
        assert_eq!(c.read(Some(mark), None).unwrap().1, "\nlast\n");
        assert_eq!(c.read(None, Some(1)).unwrap().1, "last");
    }
    #[test]
    fn guard_also_applies_to_unattended_shell() {
        assert!(check_command("rm -rf /", &[]).is_err());
        assert!(check_command("echo ok; mkfs.ext4 disk", &[]).is_err());
        assert!(check_command("git push", &["push".into()]).is_err());
        assert!(check_command("cargo test", &[]).is_ok());
    }
}
