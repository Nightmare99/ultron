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
