//! The session owns the output and metadata, never the process. Keeping an
//! entry on screen must not keep a cancelled turn or a child process alive.
use super::*;
use std::{
    sync::{
        Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use time::OffsetDateTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellStatus {
    Running,
    Exited(u32),
    Stopped,
    TimedOut,
    TerminatedByUser,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShellPage {
    #[default]
    Tail,
    From(u64),
    Before(u64),
}

#[derive(Debug, Default)]
pub struct ShellOutput {
    pub start: u64,
    pub next: u64,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct ShellRun {
    pub id: String,
    pub command: String,
    pub background: bool,
    pub subagent: Option<String>,
    pub started_at: OffsetDateTime,
    pub elapsed: Duration,
    pub status: ShellStatus,
    pub output_bytes: u64,
}

pub(crate) type Handle = Arc<Mutex<Job>>;
pub(crate) type History = Arc<Mutex<Vec<Arc<Record>>>>;

pub(crate) struct Record {
    id: String,
    job: Weak<Mutex<Job>>,
    origin: Weak<Shared>,
    command: String,
    background: AtomicBool,
    subagent: Option<String>,
    started_at: OffsetDateTime,
    started: Instant,
    finished: Mutex<Option<(ShellStatus, Duration)>>,
    output: Arc<Mutex<Capture>>,
}

impl Record {
    pub(super) fn track(
        turn: &Turn,
        command: &str,
        background: bool,
        mut job: Job,
    ) -> (String, Handle) {
        let shared = &turn.app.shared;
        job.owner = turn.id.clone();
        let handle = Arc::new(Mutex::new(job));
        let mut job = handle.lock().unwrap();
        let record = Arc::new(Self {
            id: id(),
            origin: Arc::downgrade(shared),
            job: Arc::downgrade(&handle),
            command: command.to_owned(),
            background: AtomicBool::new(background),
            subagent: turn.progress.as_ref().map(|_| turn.app.session.clone()),
            started_at: OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc()),
            started: Instant::now(),
            finished: Mutex::default(),
            output: job.output.clone(),
        });
        job.record = Some(record.clone());
        drop(job);
        let key = record.id.clone();
        shared.shell.lock().unwrap().push(record);
        (key, handle)
    }

    pub(super) fn promote(&self) {
        self.background.store(true, Ordering::Release);
    }

    pub(super) fn finish(&self, status: ShellStatus) {
        self.finished
            .lock()
            .unwrap()
            .get_or_insert_with(|| (status, self.started.elapsed()));
    }

    fn snapshot(&self) -> ShellRun {
        // poll() can call finish(), so release the completion lock first.
        let running = self.finished.lock().unwrap().is_none();
        if running && let Some(job) = self.job.upgrade() {
            let _ = job.lock().unwrap().poll();
        }
        let (status, elapsed) = self
            .finished
            .lock()
            .unwrap()
            .unwrap_or_else(|| (ShellStatus::Running, self.started.elapsed()));
        ShellRun {
            id: self.id.clone(),
            command: self.command.clone(),
            background: self.background.load(Ordering::Acquire),
            subagent: self.subagent.clone(),
            started_at: self.started_at,
            status,
            elapsed,
            output_bytes: self.output.lock().unwrap().total,
        }
    }
}

impl Backend {
    /// Shell commands launched in this session, including specialists, newest first.
    pub fn shell_runs(&self) -> Vec<ShellRun> {
        let entries = self.shared.shell.lock().unwrap().clone();
        entries.iter().rev().map(|entry| entry.snapshot()).collect()
    }

    fn shell_record(&self, id: &str) -> Result<Arc<Record>> {
        self.shared
            .shell
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|entry| entry.id == id)
            .cloned()
            .context("Unknown shell command")
    }

    /// Read a bounded page of combined stdout and stderr. Use the returned
    /// offsets to continue with From(next) or Before(start).
    pub fn shell_output(&self, id: &str, page: ShellPage) -> Result<ShellOutput> {
        let record = self.shell_record(id)?;
        record.output.lock().unwrap().page(page)
    }

    /// Stop only this process group, without cancelling the enclosing tool round.
    pub fn stop_shell(&self, id: &str) -> Result<()> {
        let record = self.shell_record(id)?;
        let handle = record.job.upgrade().context("Command already finished")?;
        let mut job = handle.lock().unwrap();
        ensure!(
            !job.poll()? && job.stop.is_none(),
            "Command already finished"
        );
        job.terminate(ShellStatus::TerminatedByUser);
        if record.background.load(Ordering::Acquire)
            && let Some(origin) = record.origin.upgrade()
        {
            origin.shell_stops.lock().unwrap().push(id.to_owned());
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_provider::*;

    #[tokio::test]
    async fn stopping_one_group_returns_the_reason_without_interrupting_other_work() {
        let (_dir, mut app, server) = setup().await;
        app.yolo = true;
        let (tx, _rx) = channel();
        let mock = async {
            respond(
                &server,
                call(
                    "one",
                    "bash_background",
                    json!({"command":"echo background; sleep 60","name":"watcher"}),
                ),
                200,
            )
            .await;
            respond(
                &server,
                call(
                    "two",
                    "execute_shell",
                    json!({"command":"echo foreground; sleep 60"}),
                ),
                200,
            )
            .await;
            let runs = tokio::time::timeout(Duration::from_secs(4), async {
                loop {
                    let runs = app.shell_runs();
                    if runs.len() == 2 && runs.iter().all(|r| r.output_bytes > 0) {
                        break runs;
                    }
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            })
            .await
            .unwrap();
            assert!(!runs[0].background && runs[1].background);
            assert_eq!(
                app.shell_output(&runs[0].id, ShellPage::Tail).unwrap().text,
                "foreground\n"
            );
            app.stop_shell(&runs[0].id).unwrap();
            let next = respond(&server, json!({"content":"OK"}), 200).await;
            assert!(
                next["messages"].as_array().unwrap().last().unwrap()["content"]
                    .as_str()
                    .unwrap()
                    .contains("terminated by user")
            );
            assert!(app.stop_shell(&runs[0].id).is_err());
            assert_eq!(app.shell_runs()[0].status, ShellStatus::TerminatedByUser);
            assert_eq!(app.shell_runs()[1].status, ShellStatus::Running);
        };
        let (result, ()) = tokio::join!(app.turn("start".into(), None, tx.clone()), mock);
        assert_eq!(result.unwrap(), "OK");
        let id = app.shell_runs()[1].id.clone();
        app.stop_shell(&id).unwrap();
        let mock = async {
            let next = respond(
                &server,
                call("three", "bash_status", json!({"job_id":id})),
                200,
            )
            .await;
            assert!(
                next.to_string()
                    .contains(&format!("Background job {id} was terminated by user"))
            );
            let last = respond(&server, json!({"content":"done"}), 200).await;
            let messages = last["messages"].as_array().unwrap();
            assert_eq!(
                last.to_string()
                    .matches(&format!("Background job {id} was terminated by user"))
                    .count(),
                1
            );
            assert!(
                messages.last().unwrap()["content"]
                    .as_str()
                    .unwrap()
                    .contains("terminated by user")
            );
        };
        let (result, ()) = tokio::join!(app.turn("check".into(), None, tx), mock);
        assert_eq!(result.unwrap(), "done");
        assert_eq!(app.shell_runs().len(), 2);
    }

    #[tokio::test]
    async fn monitor_does_not_keep_a_cancelled_foreground_command_alive() {
        let (_dir, mut app, server) = setup().await;
        app.yolo = true;
        let (tx, _rx) = channel();
        let backend = app.clone();
        let task = tokio::spawn(async move { backend.turn("wait".into(), None, tx).await });
        respond(
            &server,
            call(
                "wait",
                "execute_shell",
                json!({"command":"echo ready; sleep 60"}),
            ),
            200,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(4), async {
            while app.shell_runs().first().is_none_or(|r| r.output_bytes == 0) {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();
        app.interrupt();
        task.abort();
        let _ = task.await;
        let run = app.shell_runs().remove(0);
        assert_eq!(run.status, ShellStatus::Stopped);
        assert_eq!(
            app.shell_output(&run.id, ShellPage::Tail).unwrap().text,
            "ready\n"
        );
        app.reset(None).unwrap();
        assert!(app.shell_runs().is_empty());
        assert!(app.shell_output(&run.id, ShellPage::Tail).is_err());
    }

    #[tokio::test]
    async fn large_output_can_be_paged_in_both_directions_after_exit() {
        let (dir, mut app, server) = setup().await;
        app.yolo = true;
        let data = format!("start\n{}\nlast", "a界λ".repeat(17000));
        fs::write(dir.path().join("log.txt"), &data).unwrap();
        let (tx, _rx) = channel();
        let mock = async {
            respond(
                &server,
                call("read", "execute_shell", json!({"command":"cat log.txt"})),
                200,
            )
            .await;
            respond(&server, json!({"content":"ok"}), 200).await;
        };
        let (result, ()) = tokio::join!(app.turn("start".into(), None, tx), mock);
        result.unwrap();
        let run = app.shell_runs().remove(0);
        assert_eq!(run.status, ShellStatus::Exited(0));
        assert!(app.stop_shell(&run.id).is_err());
        let mut pos = 0;
        let mut forward = String::new();
        while pos < run.output_bytes {
            let page = app.shell_output(&run.id, ShellPage::From(pos)).unwrap();
            assert!(page.next > pos);
            forward.push_str(&page.text);
            pos = page.next;
        }
        assert_eq!(forward, data);
        let mut back = String::new();
        while pos > 0 {
            let page = app.shell_output(&run.id, ShellPage::Before(pos)).unwrap();
            assert!(page.start < pos);
            back.insert_str(0, &page.text);
            pos = page.start;
        }
        assert_eq!(back, data);
    }
}
