//! Native /v1/messages exercised through the actual Rig tool loop.
use super::*;
use crate::test_provider::*;
use tokio::net::TcpListener;

async fn fixture() -> (tempfile::TempDir, Backend, TcpListener) {
    let (dir, mut app, server) = setup().await;
    let mut options = app.settings.options.remove(&app.model).unwrap();
    app.model = "anthropic:claude-sonnet-5-6".into();
    app.settings.compact_percent = 60;
    options.max_input_tokens = Some(250_000);
    options.base_url += "/anthropic";
    // Cargo supplies this non-secret value to test processes.
    options.key_env = "CARGO_PKG_VERSION".into();
    app.settings.options.insert(app.model.clone(), options);
    (dir, app, server)
}

async fn tool(server: &TcpListener, id: &str, input: u64) -> V {
    let (req, headers) = respond_events(server, &[
        json!({"type":"message_start","message":{"usage":{"input_tokens":input}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Checking."}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":format!("private-{id}")}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":format!("opaque-{id}")}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":id,"name":"todo_read","input":{}}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":100}}),
        json!({"type":"message_stop"}),
    ]).await;
    assert!(headers.starts_with("post /anthropic/v1/messages "));
    req
}

async fn answer(server: &TcpListener, text: &str) -> V {
    respond_events(server, &[
        json!({"type":"message_start","message":{"usage":{"input_tokens":100}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        json!({"type":"message_stop"}),
    ]).await.0
}

#[tokio::test]
async fn compaction_separates_signed_tool_rounds_without_losing_results() {
    let (_dir, app, server) = fixture().await;
    let (tx, mut rx) = channel();
    let mock = async {
        tool(&server, "first", 100).await;
        // The provider's measured total crosses the configured 60% threshold.
        let original = tool(&server, "retained", 149_950).await;
        assert_eq!(
            original["messages"][1]["content"][0]["signature"],
            "private-first"
        );
        assert_eq!(
            original["messages"][1]["content"][1]["data"],
            "opaque-first"
        );
        let summary = answer(&server, "Continue the review").await;
        assert!(summary["tools"].is_null());
        assert!(!summary.to_string().contains("private-"));
        let rebuilt = tool(&server, "fresh", 100).await;
        let messages = rebuilt["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert!(messages[0].to_string().contains("Continue the review"));
        assert_eq!(messages[1]["content"][0]["type"], "tool_use");
        assert_eq!(messages[1]["content"][0]["id"], "retained");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "retained");
        assert_eq!(messages[2]["content"][0]["type"], "tool_result");
        assert_eq!(rebuilt["thinking"]["type"], "adaptive");
        let next = answer(&server, "Done").await;
        assert_eq!(
            next["messages"][3]["content"][0]["signature"],
            "private-fresh"
        );
        assert_eq!(next["messages"][3]["content"][1]["data"], "opaque-fresh");
        assert!(!next.to_string().contains("private-retained"));
        assert!(!next.to_string().contains("opaque-retained"));
    };
    let (reply, ()) = tokio::join!(app.turn("Review".into(), None, tx), mock);
    assert_eq!(reply.unwrap(), "Done");
    let mut calls = 0;
    while let Ok(e) = rx.try_recv() {
        calls += usize::from(matches!(e, Event::Tool(..)));
    }
    assert_eq!(calls, 3);
    let saved = json!(app.store.session(&app.session).unwrap()).to_string();
    assert!(saved.contains("Continue the review"));
    for data in [saved, app.logs().unwrap()] {
        assert!(!data.contains("private-") && !data.contains("opaque-"));
    }
}

fn rejected_prefix() -> V {
    json!({"error":{"type":"invalid_request_error","message":
        "Invalid signature in thinking block. The block is bound to a different conversation. PRIVATE_ERROR"}})
}

#[tokio::test]
async fn binding_rejection_retries_only_the_handshake_and_forgets_stale_blocks() {
    let (_dir, app, server) = fixture().await;
    let (tx, mut rx) = channel();
    let mock = async {
        tool(&server, "old", 100).await;
        let mut sent = respond(&server, rejected_prefix(), 400).await;
        let blocks = sent["messages"][1]["content"].as_array_mut().unwrap();
        assert_eq!(blocks[0]["signature"], "private-old");
        assert_eq!(blocks[1]["type"], "redacted_thinking");
        blocks.drain(..2);
        let retried = tool(&server, "new", 100).await;
        assert_eq!(retried, sent);
        let next = answer(&server, "Done").await;
        assert_eq!(next["messages"][1], retried["messages"][1]);
        assert_eq!(
            next["messages"][3]["content"][0]["signature"],
            "private-new"
        );
    };
    let (reply, ()) = tokio::join!(app.turn("Review".into(), None, tx), mock);
    assert_eq!(reply.unwrap(), "Done");
    let mut calls = 0;
    while let Ok(e) = rx.try_recv() {
        calls += usize::from(matches!(e, Event::Tool(..)));
    }
    assert_eq!(calls, 2);
    assert_eq!(app.usage().unwrap().total().requests, 3);
    let log = app.logs().unwrap();
    assert!(log.contains("replay.reset reason=thinking_prefix blocks=2"));
    assert!(!log.contains("PRIVATE_ERROR") && !log.contains("private-old"));
}

#[tokio::test]
async fn repeated_thinking_rejection_stops_and_keeps_attempt_numbers() {
    let (_dir, app, server) = fixture().await;
    let (tx, _rx) = channel();
    let mock = async {
        tool(&server, "old", 100).await;
        respond(&server, rejected_prefix(), 400).await;
        let second = respond(&server, rejected_prefix(), 400).await;
        assert_eq!(second["thinking"]["type"], "adaptive");
        assert_eq!(second["messages"][1]["content"][0]["type"], "tool_use");
    };
    let (result, ()) = tokio::join!(app.turn("Review".into(), None, tx), mock);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("400") && !error.contains("PRIVATE_ERROR"));
    let log = app.logs().unwrap();
    assert!(log.contains("reason=thinking_prefix attempt=1"));
    assert!(log.contains("reason=thinking_prefix attempt=2"));
    assert_eq!(log.matches("http.rejected").count(), 2);
    assert!(!log.contains("http.fallback"));
}

#[tokio::test]
async fn dropping_a_temporary_image_also_invalidates_its_thinking() {
    let (_dir, app, server) = fixture().await;
    let (tx, _rx) = channel();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8, 8)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let mock = async {
        let original = tool(&server, "inspect", 100).await;
        assert!(original.to_string().contains("base64"));
        let next = answer(&server, "Done").await;
        assert!(!next.to_string().contains("base64"));
        assert_eq!(next["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(next["messages"][2]["content"][0]["tool_use_id"], "inspect");
    };
    let (reply, ()) = tokio::join!(
        app.turn("Inspect".into(), Some(bytes.into_inner()), tx),
        mock
    );
    assert_eq!(reply.unwrap(), "Done");
    assert!(
        app.logs()
            .unwrap()
            .contains("replay.reset reason=temporary_input")
    );
}

#[tokio::test]
async fn followup_keeps_the_signed_prefix_stable_between_tool_rounds() {
    let (_dir, app, server) = fixture().await;
    let (tx, _rx) = channel();
    let mock = async {
        tool(&server, "one", 100).await;
        app.queue_followup("Check the tests".into());
        let first = tool(&server, "two", 100).await;
        assert_eq!(
            first["messages"][3]["content"][0]["text"],
            "Check the tests"
        );
        let next = answer(&server, "Done").await;
        assert_eq!(next["messages"][3]["content"][0]["text"], "Check the tests");
        assert_eq!(
            next["messages"][4]["content"][0]["signature"],
            "private-two"
        );
        assert_eq!(next["messages"][5]["content"][0]["tool_use_id"], "two");
        assert_eq!(next["messages"].as_array().unwrap().len(), 6);
    };
    let (reply, ()) = tokio::join!(app.turn("Review".into(), None, tx), mock);
    assert_eq!(reply.unwrap(), "Done");
    assert!(!app.logs().unwrap().contains("replay.reset"));
}

// Exercise the Copilot Chat and ChatGPT Responses adapters independently.
// Distinct listeners also catch a summary worker leaking into the main loop.
async fn copilot_fixture() -> (tempfile::TempDir, Backend, TcpListener, TcpListener) {
    let (dir, mut app, chat) = setup().await;
    let worker = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut opts = app.settings.options.remove(&app.model).unwrap();
    opts.max_input_tokens = Some(250_000);
    app.settings.compact_percent = 60;
    app.model = "copilot:claude-sonnet-5.6".into();
    app.settings.model = app.model.clone();
    app.settings.options.insert(app.model.clone(), opts);
    app.settings.effort.insert(app.model.clone(), "high".into());
    app.settings
        .models
        .insert("luna".into(), "chatgpt:gpt-6-luna".into());
    app.settings.compaction_model = "luna".into();
    app.settings.options.insert(
        "luna".into(),
        ModelOptions {
            base_url: format!("http://{}", worker.local_addr().unwrap()),
            timeout: Some(5),
            max_input_tokens: Some(128000),
            ..Default::default()
        },
    );
    for provider in ["copilot", "chatgpt"] {
        write(
            &app.store.home.join(format!("{provider}.json")),
            &json!({"access_token":"mock","account_id":"fixture","expires_at":now()+3600}),
        )
        .unwrap();
    }
    app.store.configure(&app.settings).unwrap();
    (dir, app, chat, worker)
}

fn signed_call(id: &str) -> V {
    let mut c = call(id, "todo_read", json!({}));
    c["reasoning_text"] = json!(format!("display-{id}"));
    c["reasoning_opaque"] = json!(format!("private-{id}"));
    c["reasoning_content"] = json!(format!("content-{id}"));
    c
}

async fn luna_reply(worker: &TcpListener, text: &str) -> V {
    let (body,headers) = respond_events(worker,&[
        json!({"type":"response.output_text.delta","delta":text}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":300,"output_tokens":20}}}),
    ]).await;
    assert!(headers.starts_with("post /responses "));
    assert_eq!(body["model"], "gpt-6-luna");
    body
}

#[tokio::test]
async fn copilot_sonnet_with_luna_compaction_resets_only_stale_reasoning() {
    let (_dir, app, chat, worker) = copilot_fixture().await;
    let (tx, mut rx) = channel();
    let server = async {
        respond(&chat, signed_call("one"), 200).await;
        let (original, _) = respond_with_usage(
            &chat,
            signed_call("two"),
            200,
            json!({"prompt_tokens":149950,"completion_tokens":100}),
        )
        .await;
        assert_eq!(original["messages"][2]["reasoning_opaque"], "private-one");
        let summary = luna_reply(&worker, "Continue with the latest result.").await;
        assert!(summary["tools"].is_null() && summary["input"].to_string().contains("Called one"));
        assert!(!summary.to_string().contains("private-"));
        assert!(summary["reasoning_effort"].is_null());
        let after = respond(&chat, signed_call("three"), 200).await;
        assert_eq!(after["model"], "claude-sonnet-5.6");
        assert_eq!(after["reasoning_effort"], "high");
        let messages = after["messages"].as_array().unwrap();
        assert!(
            messages[1]["content"]
                .as_str()
                .unwrap()
                .contains("Continue with the latest result.")
        );
        assert_eq!(messages[2]["tool_calls"][0]["id"], "two");
        assert_eq!(messages[3]["tool_call_id"], "two");
        for key in ["reasoning_text", "reasoning_opaque", "reasoning_content"] {
            assert!(
                messages[2].get(key).is_none(),
                "stale {key} after compaction"
            );
        }
        let next = respond(&chat, json!({"content":"Done"}), 200).await;
        assert_eq!(next["messages"][4]["reasoning_opaque"], "private-three");
        assert!(!next.to_string().contains("private-two"));
    };
    let (reply, ()) = tokio::join!(app.turn("Review".into(), None, tx), server);
    assert_eq!(reply.unwrap(), "Done");
    let mut calls = 0;
    while let Ok(e) = rx.try_recv() {
        calls += usize::from(matches!(e, Event::Tool(..)));
    }
    assert_eq!(calls, 3);
    let saved = app.store.session(&app.session).unwrap();
    assert_eq!(saved.model, app.model);
    assert!(!json!(saved).to_string().contains("private-"));
    assert!(
        app.usage()
            .unwrap()
            .rows
            .iter()
            .any(|r| r.kind == UsageKind::Compaction && r.model == "chatgpt:gpt-6-luna")
    );
}

#[tokio::test]
async fn copilot_signature_retry_removes_only_assistant_reasoning_once() {
    let (_dir, app, chat, _worker) = copilot_fixture().await;
    let (tx, mut rx) = channel();
    let server = async {
        respond(&chat, signed_call("tool"), 200).await;
        let mut original = respond(
            &chat,
            json!({"error":{"message":"Invalid reasoning_opaque signature"}}),
            400,
        )
        .await;
        let msg = original["messages"][2].as_object_mut().unwrap();
        for key in CHAT_REASONING {
            assert!(msg.remove(key).is_some());
        }
        let retry = respond(&chat, json!({"content":"Done"}), 200).await;
        assert_eq!(retry, original);
    };
    let (reply, ()) = tokio::join!(
        app.turn("Keep the literal reasoning_text".into(), None, tx),
        server
    );
    assert_eq!(reply.unwrap(), "Done");
    let mut calls = 0;
    while let Ok(e) = rx.try_recv() {
        calls += usize::from(matches!(e, Event::Tool(..)));
    }
    assert_eq!(calls, 1);
    let log = app.logs().unwrap();
    assert!(log.contains("replay.reset reason=thinking_signature blocks=0 fields=3"));
    assert!(!log.contains("private-tool"));
}

#[tokio::test]
async fn continue_after_copilot_400_keeps_luna_summary_and_completed_exchange() {
    let (_dir, app, chat, worker) = copilot_fixture().await;
    let (tx, mut rx) = channel();
    let server = async {
        respond(&chat, signed_call("early"), 200).await;
        respond_with_usage(
            &chat,
            signed_call("recent"),
            200,
            json!({"prompt_tokens":151000}),
        )
        .await;
        app.queue_followup("Also verify the results".into());
        luna_reply(&worker, "Earlier work completed. Finish the review.").await;
        respond(&chat, json!({"error":{"message":"invalid parameter"}}), 400).await
    };
    let (reply, rejected) = tokio::join!(app.turn("Review".into(), None, tx.clone()), server);
    assert!(reply.unwrap_err().to_string().contains("400"));
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(
        |e| matches!(e, Event::Notice(s) if s.contains("Progress saved") && s.contains("continue"))
    ));
    let mut reopened = Backend::open(app.store.clone()).unwrap();
    reopened.reset(Some(app.session.clone())).unwrap();
    let (answer, next) = tokio::join!(
        reopened.turn("continue".into(), None, tx),
        respond(&chat, json!({"content":"Done"}), 200)
    );
    assert_eq!(answer.unwrap(), "Done");
    let before = &rejected["messages"].as_array().unwrap()[1..];
    assert_eq!(
        &next["messages"].as_array().unwrap()[1..=before.len()],
        before
    );
    assert!(
        before[0]["content"]
            .as_str()
            .unwrap()
            .contains("Earlier work completed")
    );
    assert_eq!(before[1]["tool_calls"][0]["id"], "recent");
    assert_eq!(before[2]["tool_call_id"], "recent");
    assert_eq!(before[3]["content"], "Also verify the results");
    assert_eq!(next["messages"][5]["role"], "assistant");
    assert_eq!(next["messages"][6]["content"], "continue");
    assert_eq!(
        next.to_string().matches("Also verify the results").count(),
        1
    );
    assert!(!next.to_string().contains("private-"));
}

#[tokio::test]
async fn switch_between_copilot_and_responses_within_one_tool_loop() {
    let (_dir, mut ui, chat, worker) = copilot_fixture().await;
    let sonnet = ui.model.clone();
    let agent = ui.clone();
    let (tx, mut rx) = channel();
    let server = async {
        // This reading would trigger compaction on the smaller model if reused.
        let (first, _) = respond_with_usage(
            &chat,
            signed_call("one"),
            200,
            json!({"prompt_tokens":120000,"completion_tokens":100}),
        )
        .await;
        assert_eq!(first["model"], "claude-sonnet-5.6");
        ui.select_model("luna").unwrap();
        ui.queue_followup("check the queue".into());
        let (second,_) = respond_events(&worker,&[
            json!({"type":"response.output_item.done","output_index":0,
                "item":{"type":"reasoning","encrypted_content":"ciphertext"}}),
            json!({"type":"response.output_item.done","output_index":1,
                "item":{"type":"function_call","name":"todo_read","arguments":"{}","call_id":"two"}}),
            json!({"type":"response.completed","response":{"usage":{"input_tokens":900,"output_tokens":80}}}),
        ]).await;
        assert_eq!(second["model"], "gpt-6-luna");
        assert!(!second["tools"].is_null());
        assert!(second["reasoning_effort"].is_null());
        assert_eq!(second["input"][1]["call_id"], "one");
        assert_eq!(second["input"][2]["type"], "function_call_output");
        assert_eq!(second["input"][2]["call_id"], "one");
        assert!(second["input"][3].to_string().contains("check the queue"));
        assert!(!second.to_string().contains("private-one"));
        ui.select_model(&sonnet).unwrap();
        let third = respond(&chat, signed_call("three"), 200).await;
        assert_eq!(third["model"], "claude-sonnet-5.6");
        assert_eq!(third["reasoning_effort"], "high");
        assert_eq!(third["messages"][6]["tool_call_id"], "two");
        let raw = third.to_string();
        assert!(!raw.contains("private-one") && !raw.contains("ciphertext"));
        assert_eq!(raw.matches("check the queue").count(), 1);
        ui.select_model("luna").unwrap();
        let last = luna_reply(&worker, "Done").await;
        assert!(!last.to_string().contains("ciphertext"));
        assert!(
            last["input"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["type"] == "function_call_output" && m["call_id"] == "three")
        );
    };
    let (result, ()) = tokio::join!(agent.turn("start".into(), None, tx), server);
    assert_eq!(result.unwrap(), "Done");
    let saved = ui.store.session(&ui.session).unwrap();
    assert_eq!(saved.model, "luna");
    assert_eq!(saved.context_tokens, Some(320));
    assert_eq!(saved.transcript.len(), 3);
    let mut changes = vec![];
    let mut tools = 0;
    while let Ok(e) = rx.try_recv() {
        match e {
            Event::ModelChanged(name) => changes.push(name),
            Event::Tool(..) => tools += 1,
            _ => {}
        }
    }
    assert_eq!(changes, ["luna", sonnet.as_str(), "luna"]);
    assert_eq!(tools, 3);
    assert!(ui.logs().unwrap().lines().any(|line| line.contains("turn.complete") && line.contains("model=chatgpt:gpt-6-luna")));
    let usage = ui.usage().unwrap();
    assert_eq!(usage.rows.len(), 2);
    assert!(
        usage
            .rows
            .iter()
            .all(|r| r.requests == 2 && r.kind == UsageKind::Chat)
    );
}

#[tokio::test]
async fn switch_during_summary_keeps_the_summary_and_uses_the_new_main_model() {
    let (_dir, mut ui, chat, worker) = copilot_fixture().await;
    let agent = ui.clone();
    let (tx, _rx) = channel();
    let server = async {
        respond_with_usage(
            &chat,
            signed_call("recent"),
            200,
            json!({"prompt_tokens":155000}),
        )
        .await;
        let summary = luna_reply(&worker, "Continue the job.").await;
        assert!(summary["tools"].is_null());
        ui.select_model("luna").unwrap();
        let next = luna_reply(&worker, "Done").await;
        assert!(next["tools"].is_array());
        assert!(next["input"][0].to_string().contains("Continue the job."));
        assert_eq!(next["input"][2]["call_id"], "recent");
    };
    let (result, ()) = tokio::join!(agent.turn("Review".into(), None, tx), server);
    assert_eq!(result.unwrap(), "Done");
    assert_eq!(ui.store.session(&ui.session).unwrap().model, "luna");
    assert_eq!(ui.usage().unwrap().total().requests, 3);
}
