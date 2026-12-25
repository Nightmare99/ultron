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
fn composer_send_and_global_quit_shortcuts_restore_terminal_input() {
    // F5, a local command, optional Shift+Tab for Preview, then send.
    // Also quit with a live draft via Ctrl+Q and Ctrl+D.
    for keys in [
        "\x1b[15~/quit\x1b[13;5u",
        "\x1b[15~/quit\x1b[Z\x1b[13;5u",
        "\x1b[15~/quit\n",
        "\x1b[15~/quit\x1b[Z\n",
        "\x1b[15~unsent\t\x11",
        "\x1b[15~unsent\x04",
        "\x1b[15~unsent\x1b[113;5u",
    ] {
        exercise(&[], keys);
    }
}

#[test]
fn tab_title_follows_conversation_changes_and_restores_on_quit() {
    exercise(
        &[
            ("/rename Parser", "Parser · Ultron"),
            ("/new", "Ultron"),
            ("/resume Parser", "Parser · Ultron"),
        ],
        "\x11",
    );
}

fn exercise(commands: &[(&str, &str)], keys: &str) {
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
    let mut bytes = Vec::new();
    let mut expect = |pattern: &[u8]| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !bytes.windows(pattern.len()).any(|window| window == pattern) {
            let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                let _ = child.kill();
                let _ = child.wait();
                panic!("missing {pattern:?} with {keys:?}");
            };
            bytes.extend(chunk);
        }
        let end = bytes
            .windows(pattern.len())
            .position(|w| w == pattern)
            .unwrap()
            + pattern.len();
        bytes.drain(..end);
    };
    expect(b"\x1b[22;0t");
    expect(b"\x1b[>1u");
    expect(b"\x1b]0;Ultron\x07");
    for (command, title) in commands {
        write!(writer, "{command}\r").unwrap();
        writer.flush().unwrap();
        expect(format!("\x1b]0;{title}\x07").as_bytes());
    }
    writer.write_all(keys.as_bytes()).unwrap();
    writer.flush().unwrap();
    expect(b"\x1b[23;0t");
    expect(b"\x1b[<1u");
    assert!(child.wait().unwrap().success());
}
