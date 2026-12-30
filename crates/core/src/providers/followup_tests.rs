//! Inspect the ordered messages sent across real Rig tool rounds.
use super::*;
use crate::test_provider::*;

fn sequence(req: &V) -> Vec<String> {
    req["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|msg| match msg["role"].as_str()? {
            "user" => Some(msg["content"].as_str().unwrap().to_owned()),
            "tool" => Some(format!("result {}", msg["tool_call_id"].as_str().unwrap())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn followups_stay_at_their_original_tool_boundary_and_survive_resume() {
    let (_dir, app, server) = setup().await;
    let (tx, mut rx) = channel();
    let mock = async {
        let run = |id| call(id, "todo_read", json!({}));
        respond(&server, run("one"), 200).await;
        app.queue_followup("check tests".into());
        let first = respond(&server, run("two"), 200).await;
        let next = respond(&server, run("three"), 200).await;
        assert_eq!(sequence(&first), ["start", "result one", "check tests"]);
        assert_eq!(
            sequence(&next),
            ["start", "result one", "check tests", "result two"]
        );
        // Both messages are intentional, including the repeated text.
        app.queue_followup("check tests".into());
        app.queue_followup("also lint".into());
        let last = respond(&server, json!({"content":"Done"}), 200).await;
        assert_eq!(
            sequence(&last),
            [
                "start",
                "result one",
                "check tests",
                "result two",
                "result three",
                "check tests",
                "also lint"
            ]
        );
    };
    let (reply, ()) = tokio::join!(app.turn("start".into(), None, tx.clone()), mock);
    assert_eq!(reply.unwrap(), "Done");
    let mut consumed = vec![];
    while let Ok(event) = rx.try_recv() {
        if let Event::FollowUp(text) = event {
            consumed.push(text)
        }
    }
    assert_eq!(consumed, ["check tests", "check tests", "also lint"]);
    assert!(app.take_pending().is_empty());
    let session = app.store.session(&app.session).unwrap();
    assert_eq!(
        session
            .transcript
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        ["start", "check tests", "check tests", "also lint", "Done"]
    );
    let (reply, next) = tokio::join!(
        app.turn("continue".into(), None, tx),
        respond(&server, json!({"content":"OK"}), 200)
    );
    assert_eq!(reply.unwrap(), "OK");
    assert_eq!(
        sequence(&next),
        [
            "start",
            "result one",
            "check tests",
            "result two",
            "result three",
            "check tests",
            "also lint",
            "continue"
        ]
    );
}

#[tokio::test]
async fn steering_a_subagent_does_not_repeat_after_its_next_tool() {
    let (dir, app, server) = setup().await;
    fs::write(dir.path().join("input.txt"), "example").unwrap();
    let (tx, _rx) = channel();
    let mock = async {
        let run = |id| call(id, "read_file", json!({"file_path":"input.txt"}));
        respond(&server, run("one"), 200).await;
        let id = app.agent_runs()[0].id.clone();
        app.steer(&id, "inspect this").unwrap();
        let applied = respond(&server, run("two"), 200).await;
        assert!(app.agent_runs()[0].pending.is_empty());
        let next = respond(&server, json!({"content":"Ready"}), 200).await;
        let mut expected = sequence(&applied);
        assert_eq!(
            expected.last().unwrap(),
            "Follow-up instructions\ninspect this"
        );
        expected.push("result two".into());
        assert_eq!(sequence(&next), expected);
    };
    let (reply, ()) = tokio::join!(app.turn("/agent reviewer Review".into(), None, tx), mock);
    assert!(reply.unwrap().contains("Ready"));
}

#[tokio::test]
async fn context_retry_reuses_the_same_batch_and_leaves_later_input_queued() {
    let (_dir, app, server) = setup().await;
    let (tx, mut rx) = channel();
    let mock = async {
        respond(&server, call("one", "todo_read", json!({})), 200).await;
        app.queue_followup("first addition".into());
        let rejected = respond(
            &server,
            json!({"error":{"code":"context_length_exceeded"}}),
            400,
        )
        .await;
        assert_eq!(sequence(&rejected).last().unwrap(), "first addition");
        app.queue_followup("during recovery".into());
        let summary = respond(&server, json!({"content":"prior context"}), 200).await;
        assert!(!summary.to_string().contains("first addition"));
        let retry = respond(&server, call("two", "todo_read", json!({})), 200).await;
        assert_eq!(&sequence(&retry)[1..], ["result one", "first addition"]);
        let next = respond(&server, json!({"content":"Done"}), 200).await;
        app.queue_followup("next turn".into());
        assert_eq!(
            &sequence(&next)[1..],
            [
                "result one",
                "first addition",
                "result two",
                "during recovery"
            ]
        );
    };
    let (reply, ()) = tokio::join!(app.turn("earlier task ".repeat(1500), None, tx), mock);
    assert_eq!(reply.unwrap(), "Done");
    let mut events = vec![];
    while let Ok(e) = rx.try_recv() {
        if let Event::FollowUp(s) = e {
            events.push(s);
        }
    }
    assert_eq!(events, ["first addition", "during recovery"]);
    assert_eq!(app.take_pending(), ["next turn"]);
}

#[tokio::test]
async fn failed_turn_recovers_delivered_messages_once() {
    let (_dir, app, server) = setup().await;
    let (tx, _rx) = channel();
    let mock = async {
        respond(&server, call("one", "todo_read", json!({})), 200).await;
        app.queue_followup("recover this".into());
        respond(&server, json!({"error":{"message":"rejected"}}), 400).await;
    };
    let (reply, ()) = tokio::join!(app.turn("task".into(), None, tx), mock);
    assert!(reply.is_err());
    let saved = app.store.session(&app.session).unwrap();
    assert_eq!(
        json!(saved.history)
            .to_string()
            .matches("recover this")
            .count(),
        1
    );
    assert_eq!(
        saved
            .transcript
            .iter()
            .filter(|(_, s)| s == "recover this")
            .count(),
        1
    );
}

#[tokio::test]
async fn display_activity_survives_a_fork_at_the_original_message_boundaries() {
    let (dir, app, server) = setup().await;
    fs::write(dir.path().join("sample.txt"), "alpha\nbeta").unwrap();
    let (tx, _rx) = channel();
    let mock = async {
        let mut first = call("one", "read_file", json!({"file_path":"sample.txt"}));
        first["content"] = json!("Reading **sample.txt**");
        first["reasoning_text"] = json!("ephemeral thinking");
        respond(&server, first, 200).await;
        app.queue_followup("check formatting".into());
        respond(
            &server,
            call(
                "two",
                "notify",
                json!({"level":"success","message":"**Passed**"}),
            ),
            200,
        )
        .await;
        respond(&server, call("three", "todo_read", json!({})), 200).await;
        respond(&server, json!({"content":"# Done"}), 200).await;
    };
    let (reply, ()) = tokio::join!(app.turn("start".into(), None, tx), mock);
    assert_eq!(reply.unwrap(), "# Done");
    let session = app.store.session(&app.session).unwrap();
    assert!(!json!(&session).to_string().contains("ephemeral thinking"));
    let fork = app.store.fork(&session.id, None).unwrap();
    for saved in [session, fork] {
        let items = saved.into_activity().collect::<Vec<_>>();
        assert!(
            matches!(&items[..], [
            Activity::Message(a, start),
            Activity::Message(b, prose),
            Activity::Tool(name, path),
            Activity::Result(_, result),
            Activity::Message(c, extra),
            Activity::Notification(Level::Success, note),
            Activity::Message(d, answer)
        ] if a == "You" && start == "start" && b == "Ultron" && prose == "Reading **sample.txt**"
        && name == "read_file" && path == "sample.txt" && result.starts_with("Read 2 lines")
        && c == "You" && extra == "check formatting" && note == "**Passed**" && d == "Ultron" && answer == "# Done"),
            "{items:?}"
        );
    }
}

#[tokio::test]
async fn continue_after_rejection_restores_full_results_and_each_followup_once() {
    let (dir, app, server) = setup().await;
    fs::write(
        dir.path().join("source.txt"),
        format!("{}\ndetail past the preview", "x".repeat(8100)),
    )
    .unwrap();
    let (tx, _rx) = channel();
    let mock = async {
        let mut inspect = call("read", "read_file", json!({"file_path":"source.txt"}));
        inspect["content"] = json!("Inspecting source.");
        respond(&server, inspect, 200).await;
        app.queue_followup("first request".into());
        respond(&server, call("plan", "todo_read", json!({})), 200).await;
        app.queue_followup("second request".into());
        respond(&server, json!({"error":{"message":"bad request"}}), 400).await
    };
    let (result, rejected) = tokio::join!(app.turn("start".into(), None, tx.clone()), mock);
    assert!(result.unwrap_err().to_string().contains("400"));
    let (result, continued) = tokio::join!(
        app.turn("continue".into(), None, tx),
        respond(&server, json!({"content":"ok"}), 200)
    );
    assert_eq!(result.unwrap(), "ok");
    let messages = &continued["messages"].as_array().unwrap()[1..];
    assert_eq!(
        sequence(&continued),
        [
            "start",
            "result read",
            "first request",
            "result plan",
            "second request",
            "continue"
        ]
    );
    assert_eq!(
        &messages[..messages.len() - 2],
        &rejected["messages"].as_array().unwrap()[1..]
    );
    assert_eq!(messages[1]["content"], "Inspecting source.");
    assert!(
        messages[2]["content"]
            .as_str()
            .unwrap()
            .contains("detail past the preview")
    );
    assert!(!continued.to_string().contains("Started read_file"));
}

#[tokio::test]
async fn failed_recovery_warns_without_claiming_progress_was_saved() {
    let (_dir, app, server) = setup().await;
    let (tx, mut rx) = channel();
    let mock = async {
        respond(&server, call("first", "todo_read", json!({})), 200).await;
        // Make the session destination unwritable even when testing as root.
        std::fs::create_dir(
            app.store
                .home
                .join("sessions")
                .join(format!("{}.json", app.session)),
        )
        .unwrap();
        respond(&server, json!({"error":{"message":"bad request"}}), 400).await
    };
    let (result, _) = tokio::join!(app.turn("start".into(), None, tx), mock);
    assert!(result.unwrap_err().to_string().contains("400"));
    let notices = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|event| match event {
            Event::Notice(text) => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(notices.iter().any(|s| s.contains("Could not save")));
    assert!(!notices.iter().any(|s| s.contains("Progress saved")));
    assert!(app.logs().unwrap().contains("turn.recovery_failed"));
}

#[tokio::test]
async fn broken_stream_saves_only_visible_partial_prose() {
    let (_dir, app, server) = setup().await;
    let (tx, _rx) = channel();
    let frames = [
        json!({"choices":[{"delta":{"reasoning_text":"hidden fragment","content":"Visible fragment"}}]}),
    ];
    let (reply, _) = tokio::join!(
        app.turn("start".into(), None, tx.clone()),
        respond_events(&server, &frames)
    );
    assert!(reply.is_err());
    let saved = app.store.session(&app.session).unwrap();
    assert!(!json!(&saved).to_string().contains("hidden fragment"));
    assert!(
        saved
            .into_activity()
            .any(|e| matches!(e,Activity::Message(_,t) if t=="Visible fragment"))
    );
    let (reply, next) = tokio::join!(
        app.turn("continue".into(), None, tx),
        respond(&server, json!({"content":"Done"}), 200)
    );
    assert_eq!(reply.unwrap(), "Done");
    assert_eq!(next.to_string().matches("Visible fragment").count(), 1);
}

#[tokio::test]
async fn interrupt_during_a_tool_keeps_prior_results_without_dangling_tool_calls() {
    let (_dir, app, server) = setup().await;
    let (tx, mut rx) = channel();
    let mock = async {
        respond(&server, call("kept", "todo_read", json!({})), 200).await;
        respond(
            &server,
            call("unfinished", "ask_user", json!({"question":"Proceed?"})),
            200,
        )
        .await;
        while let Some(e) = rx.recv().await {
            if let Event::Question { reply, .. } = e {
                app.interrupt();
                drop(reply);
                return;
            }
        }
        panic!("Expected a question");
    };
    let (result, ()) = tokio::join!(app.turn("start".into(), None, tx.clone()), mock);
    assert!(result.is_err());
    let saved = app.store.session(&app.session).unwrap();
    let history = json!(saved.history).to_string();
    assert!(history.contains("kept") && !history.contains("unfinished"));
    let (result, next) = tokio::join!(
        app.turn("continue".into(), None, tx),
        respond(&server, json!({"content":"Done"}), 200)
    );
    assert_eq!(result.unwrap(), "Done");
    assert_eq!(sequence(&next), ["start", "result kept", "continue"]);
}
