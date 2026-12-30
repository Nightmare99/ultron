use super::*;
use portable_pty::{Child, CommandBuilder, PtySize};
use std::io::{Read, Seek, SeekFrom, Write};
use std::process::{Command, Stdio};
mod history;
use history::Record;
pub(super) use history::{Handle, History};
pub use history::{ShellOutput, ShellPage, ShellRun, ShellStatus};

#[derive(Default)]
struct Capture {
    tail: Vec<u8>,
    total: u64,
    log: Option<fs::File>,
    archive: Option<tempfile::TempPath>,
}

impl Capture {
    fn append(&mut self, chunk: &[u8]) {
        // Small foreground commands stay in memory. Spill larger captures to a
        // private temporary file and close the descriptor once readers finish.
        if self.log.is_none()
            && self.total == self.tail.len() as u64
            && self.tail.len() + chunk.len() > 65536
            && let Ok(file) = tempfile::NamedTempFile::new()
        {
            let (mut file, path) = file.into_parts();
            if file.write_all(&self.tail).is_ok() {
                self.archive = Some(path);
                self.log = Some(file);
            }
        }
        if let Some(log) = &mut self.log
            && log.write_all(chunk).is_err()
        {
            self.log = None;
            self.archive = None;
        }
        self.total += chunk.len() as u64;
        self.tail.extend_from_slice(chunk);
        if self.tail.len() > 65536 {
            self.tail.drain(..16384);
        }
    }
    fn page(&mut self, page: ShellPage) -> Result<ShellOutput> {
        // Bound work for a single screen, and leave room for UTF-8 replacement
        // characters and the status header in a bash_output tool result.
        const PAGE: u64 = 15000;
        let (mut start, end) = match page {
            ShellPage::From(offset) => (
                offset.min(self.total),
                offset.saturating_add(PAGE).min(self.total),
            ),
            ShellPage::Before(offset) => {
                let end = offset.min(self.total);
                (end.saturating_sub(PAGE), end)
            }
            ShellPage::Tail => (self.total.saturating_sub(PAGE), self.total),
        };
        let base = self.total - self.tail.len() as u64;
        let n = (end - start) as usize;
        let mut buf;
        let mut bytes = if start >= base {
            let i = (start - base) as usize;
            &self.tail[i..i + n]
        } else {
            let mut archived;
            let log = if let Some(path) = &self.archive {
                archived = fs::File::open(path)?;
                &mut archived
            } else {
                self.log
                    .as_mut()
                    .context("Earlier command output unavailable")?
            };
            log.seek(SeekFrom::Start(start))?;
            buf = vec![0; n];
            let result = log.read_exact(&mut buf);
            log.seek(SeekFrom::End(0))?;
            result?;
            buf.as_slice()
        };
        // Do not split a valid multibyte character when paging either way.
        if start > 0 && !matches!(page, ShellPage::From(_)) {
            let skip = bytes
                .iter()
                .take(3)
                .take_while(|&&b| b & 0xc0 == 0x80)
                .count();
            if skip < bytes.len() {
                bytes = &bytes[skip..];
                start += skip as u64;
            }
        }
        let n = match std::str::from_utf8(bytes) {
            Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => e.valid_up_to(),
            _ => bytes.len(),
        };
        Ok(ShellOutput {
            start,
            next: start + n as u64,
            text: String::from_utf8_lossy(&bytes[..n]).into_owned(),
        })
    }

    fn read(&mut self, offset: Option<u64>, lines: Option<u64>) -> Result<(u64, String)> {
        let page = self.page(offset.map_or(ShellPage::Tail, ShellPage::From))?;
        let body = if let Some(lines) = lines {
            let skip = page.text.lines().count().saturating_sub(lines as usize);
            page.text.lines().skip(skip).collect::<Vec<_>>().join("\n")
        } else {
            page.text
        };
        Ok((page.next, body))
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
    stop: Option<ShellStatus>,
    record: Option<Arc<Record>>,
    label: String,
}
impl Drop for Job {
    fn drop(&mut self) {
        if self.status.is_none() || self.readers.iter().any(|r| !r.is_finished()) {
            if self.stop.is_none() {
                self.terminate(ShellStatus::Stopped);
            }
            let _ = self.child.wait();
        }
        self.finish();
        let mut output = self.output.lock().unwrap();
        if output.archive.is_some() && self.readers.iter().all(|r| r.is_finished()) {
            output.log = None;
            output.tail = Vec::new();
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
    fn terminate(&mut self, reason: ShellStatus) {
        self.stop.get_or_insert(reason);
        self.finish();
        terminate_group(self.child.process_id());
        let _ = self.child.kill();
    }
    fn finish(&self) {
        if let Some(record) = &self.record {
            record.finish(self.stop.unwrap_or_else(|| {
                self.status
                    .map(ShellStatus::Exited)
                    .unwrap_or(ShellStatus::Stopped)
            }));
        }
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
                stop: None,
                record: None,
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
                stop: None,
                record: None,
                label,
            })
        }
    }
    pub(super) fn interrupt(&mut self) -> bool {
        if self.poll().unwrap_or(false) || self.stop.is_some() {
            return false;
        }
        self.terminate(ShellStatus::Stopped);
        true
    }
    fn poll(&mut self) -> Result<bool> {
        if self.status.is_none() {
            self.status = self.child.try_wait()?.map(|s| s.exit_code())
        }
        let complete = self.status.is_some() && self.readers.iter().all(|r| r.is_finished());
        if complete {
            self.finish();
        }
        Ok(complete)
    }
    fn status_line(&self) -> String {
        let state = match (self.status, self.stop) {
            (_, Some(ShellStatus::TerminatedByUser)) => "terminated by user".into(),
            (_, Some(ShellStatus::TimedOut)) => "timed out".into(),
            (Some(code), Some(_)) => format!("stopped · exit {code}"),
            (None, Some(_)) => "stopping".into(),
            (Some(code), None) => format!("exit {code}"),
            (None, None) => "running".into(),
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
        for (id, handle) in jobs.lock().unwrap().iter() {
            let mut job = handle.lock().unwrap();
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
        let background = name == "bash_background";
        let job = Job::launch(
            &turn.app.store.root,
            cmd,
            pty,
            a["name"].as_str().unwrap_or(cmd).into(),
            background,
        )?;
        let (key, handle) = Record::track(turn, cmd, background, job);
        if let Some(input) = a["input"].as_str() {
            let stdin = handle.lock().unwrap().stdin.clone();
            if let Err(e) = write_input(stdin, input.to_owned()).await {
                let job = handle.lock().unwrap();
                if job.stop == Some(ShellStatus::TerminatedByUser) {
                    return Ok(job.report());
                }
                return Err(e);
            }
        }
        let after = turn.app.settings.foreground_promote_after_seconds;
        if !background {
            if !pty {
                handle.lock().unwrap().stdin.take();
            }
            let soft = Duration::from_secs(after);
            let promote = after > 0
                && soft < limit
                && !pty
                && a["input"].is_null()
                && turn.progress.is_none();
            loop {
                {
                    let mut job = handle.lock().unwrap();
                    if job.poll()? || job.stop == Some(ShellStatus::TerminatedByUser) {
                        return Ok(job.report());
                    }
                    if start.elapsed() >= limit {
                        job.terminate(ShellStatus::TimedOut);
                        bail!("Timeout\n{}", job.report())
                    }
                    if promote && start.elapsed() >= soft {
                        // Transfer the live handle and its existing readers. No
                        // subprocess restart, second approval or output gap.
                        if let Some(record) = &job.record {
                            record.promote();
                        }
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        }
        {
            let mut jobs = jobs.lock().unwrap();
            ensure!(!turn.cancel.is_cancelled(), "Interrupted");
            jobs.insert(key.clone(), handle.clone());
        }
        // Reap and record the end even when nobody is watching the view.
        let weak = Arc::downgrade(&handle);
        let timeout = (background && a["timeout"].is_number()).then_some(limit);
        tokio::spawn(async move {
            loop {
                let tick = Duration::from_millis(200);
                let wait = timeout.map_or(tick, |t| t.saturating_sub(start.elapsed()).min(tick));
                tokio::time::sleep(wait).await;
                let Some(handle) = weak.upgrade() else { break };
                let mut job = handle.lock().unwrap();
                if !matches!(job.poll(), Ok(false)) || job.stop.is_some() {
                    break;
                }
                if timeout.is_some_and(|max| start.elapsed() >= max) {
                    job.terminate(ShellStatus::TimedOut);
                    break;
                }
            }
        });
        if background {
            return Ok(format!("job_id: {key}"));
        }
        turn.log(
            "INFO",
            &format!("shell.promoted job={key} after_seconds={after}"),
        );
        return Ok(format!(
            "Promoted to background after {after}s\njob_id: {key}\nUse bash_status, bash_output or bash_wait to follow this job, or bash_kill to stop it. The foreground timeout no longer applies."
        ));
    }
    let key = a["job_id"].as_str().context("Missing job_id")?;
    let lookup = || {
        jobs.lock()
            .unwrap()
            .get(key)
            .cloned()
            .context("Unknown job")
    };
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
            let handle = lookup()?;
            let mut job = handle.lock().unwrap();
            job.poll()?;
            ensure!(
                job.stop != Some(ShellStatus::TerminatedByUser),
                "Job terminated by user"
            );
            ensure!(job.status.is_none(), "Job already finished");
            job.stdin.clone()
        };
        let bytes = input.len();
        write_input(stdin, input).await?;
        let handle = lookup()?;
        let job = handle.lock().unwrap();
        return Ok(format!("Sent {bytes} bytes · {}", job.status_report(key)));
    }
    let start = std::time::Instant::now();
    loop {
        {
            let handle = lookup()?;
            let mut job = handle.lock().unwrap();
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
                if job.stop.is_none() {
                    job.terminate(ShellStatus::Stopped);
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
