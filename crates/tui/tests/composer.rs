//! Send actual terminal input through Crossterm, including keyboard mode setup
//! and restoration, without connecting to a model.
#![cfg(unix)]
use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use std::{
    io::{Read, Write},
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
fn ctrl_enter_and_line_feed_submit_the_expanded_composer() {
    for (tab, send) in [
        ("", "\x1b[13;5u"),
        ("\x1b[Z", "\x1b[13;5u"),
        ("", "\n"),
        ("\x1b[Z", "\n"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let pty = NativePtySystem::default()
            .openpty(PtySize::default())
            .unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_ultron"));
        cmd.arg("--no-motion");
        cmd.cwd(dir.path());
        cmd.env("ULTRON_HOME", dir.path().join("profile"));
        cmd.env("ULTRON_NO_UPDATE_CHECK", "1");
        cmd.env("ULTRON_MODEL", "ollama:mock");
        let mut child = pty.slave.spawn_command(cmd).unwrap();
        drop(pty.slave);
        let mut writer = pty.master.take_writer().unwrap();
        let mut reader = pty.master.try_clone_reader().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut expect = |pattern: &[u8]| {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut bytes = Vec::new();
            while !bytes.windows(pattern.len()).any(|window| window == pattern) {
                let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                else {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("missing {pattern:?} in {tab:?} with {send:?}");
                };
                bytes.extend(chunk);
            }
        };
        expect(b"\x1b[>1u");
        // F5, a local command, optional Shift+Tab for Preview, then send.
        write!(writer, "\x1b[15~/quit{tab}{send}").unwrap();
        writer.flush().unwrap();
        expect(b"\x1b[<1u");
        assert!(child.wait().unwrap().success());
    }
}
