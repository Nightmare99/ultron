// Exercise real CLI + Rig + HTTP, with no API account or external network.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};
use ultron_core::Store;
#[test]
fn streaming_round_trip_edit_restore_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    let home = tmp.path().join("state");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("sample.txt"), "before").unwrap();
    fs::write(root.join("AGENTS.md"), "Test workspace guidance").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = server.local_addr().unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_ultron"))
        .args(["-m", "openai:fixture", "change file"])
        .current_dir(&root)
        .env("ULTRON_HOME", &home)
        .env("OPENAI_BASE_URL", format!("http://{addr}/v1"))
        .env("OPENAI_API_KEY", "test")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    server.set_nonblocking(true).unwrap();
    for step in 0..3 {
        let start = std::time::Instant::now();
        let mut stream = loop {
            if let Ok((s, _)) = server.accept() {
                break s;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "Missing request {step}"
            );
            std::thread::sleep(Duration::from_millis(20))
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap()
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let req: Value = serde_json::from_slice(&body).unwrap();
        assert!(
            req["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("You are ULTRON")
        );
        let system = req["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("Ultron from the Marvel comics"));
        assert!(system.contains("Omit emoji"));
        assert_eq!(system.matches("Test workspace guidance").count(), 1);
        assert!(!system.contains("read_project_instructions"));
        let tools = req["tools"].as_array().unwrap();
        for name in include_str!("clanker-tools.txt").lines() {
            assert!(
                tools.iter().any(|t| t["function"]["name"] == name),
                "Missing {name}"
            );
        }
        if step > 0 {
            assert_eq!(
                req["messages"].as_array().unwrap().last().unwrap()["role"],
                "tool"
            );
        }
        let delta = if step == 2 {
            json!({"content":"Done."})
        } else {
            let (name, args) = if step == 0 {
                ("read_file", json!({"file_path":"sample.txt"}))
            } else {
                (
                    "edit_file",
                    json!({"file_path":"sample.txt","old_string":"before","new_string":"after"}),
                )
            };
            json!({"tool_calls":[{"index":0,"id":format!("call_{step}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]})
        };
        let frame = json!({"choices":[{"delta":delta,"finish_reason":if step==2{"stop"}else{"tool_calls"}}]});
        let content = format!("data: {frame}\n\ndata: [DONE]\n\n");
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",content.len(),content).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "Done.");
    assert_eq!(
        fs::read_to_string(root.join("sample.txt")).unwrap(),
        "after"
    );
    let s = Store::new(root.clone(), home.clone()).unwrap();
    let key = s.sessions().unwrap().remove(0).0;
    assert_eq!(s.session(&key).unwrap().transcript.len(), 2);
    let other = tmp.path().join("another-repo");
    fs::create_dir(&other).unwrap();
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_ultron"))
            .args(args)
            .current_dir(&other)
            .env("ULTRON_HOME", &home)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    run(&["--resume", &key, "--rename", "A named conversation"]);
    let saved = run(&["--history"]);
    assert!(saved.contains("A named conversation"));
    let other_store = Store::new(other.clone(), home.clone()).unwrap();
    let mut b = ultron_core::Backend::open(other_store).unwrap();
    b.reset(Some("A NAMED CONVERSATION".into())).unwrap();
    assert_eq!(b.session, key);
    let restored = b.store.session("A named conversation").unwrap();
    assert_eq!(restored.transcript[1].1, "Done.");
    assert_eq!(b.store.command_history().unwrap(), vec!["change file"]);
    assert!(b.store.undo(&key, true).is_err());
    assert!(fs::read_dir(&other).unwrap().next().is_none());
    assert!(home.join("sessions").join(format!("{key}.json")).is_file());
    assert!(!root.join(".ultron").exists());
    s.undo(&key, true).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("sample.txt")).unwrap(),
        "before"
    );
}
