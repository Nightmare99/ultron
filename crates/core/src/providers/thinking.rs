//! Decode only provider-designated display text. Signed protocol state stays in Replay.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Thinking {
    pub(super) visible: String,
    pending: String,
    closing: Option<&'static str>,
    answered: bool,
    sections: BTreeSet<(u64, u64)>,
}

// Read known text fields only. Never stringify a provider block or metadata.
fn readable(block: &V) -> String {
    match block {
        V::String(s) => s.clone(),
        V::Array(parts) => parts.iter().map(readable).collect(),
        V::Object(_)
            if matches!(
                block["type"].as_str(),
                None | Some(
                    "thinking"
                        | "reasoning"
                        | "reasoning_content"
                        | "summary_text"
                        | "reasoning_text"
                        | "text"
                        | "reasoning.summary"
                        | "reasoning.text"
                )
            ) =>
        {
            [
                "summary",
                "thinking",
                "reasoning",
                "reasoning_content",
                "text",
                "content",
            ]
            .iter()
            .filter_map(|k| block.get(k))
            .map(readable)
            .find(|s| !s.is_empty())
            .unwrap_or_default()
        }
        _ => String::new(),
    }
}

impl Thinking {
    pub(super) fn chat(&mut self, delta: &V) -> String {
        let mut body = String::new();
        let mut marked = String::new();
        match &delta["content"] {
            V::Array(blocks) => {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("thinking" | "reasoning" | "reasoning_content" | "reasoning_text") => {
                            marked += &readable(block)
                        }
                        Some("text" | "output_text") => {
                            body += block["text"].as_str().unwrap_or("")
                        }
                        _ => {}
                    }
                }
            }
            V::String(s) => body.push_str(s),
            _ => {}
        }
        if marked.is_empty() {
            marked = [
                "reasoning_text",
                "reasoning_content",
                "reasoning",
                "thinking",
                "reasoning_details",
            ]
            .iter()
            .filter_map(|k| delta.get(k))
            .map(readable)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        }
        self.visible += &marked;
        self.split_prefix(body)
    }

    // Some local models put a leading <think> block in content. Hold only a
    // possible split marker. Literal tags in the answer (e.g. code) stay intact.
    fn split_prefix(&mut self, mut body: String) -> String {
        if self.answered {
            return body;
        }
        if !self.pending.is_empty() {
            self.pending += &body;
            body = std::mem::take(&mut self.pending);
        }
        let mut rest = body.as_str();
        if self.closing.is_none() {
            let start = rest.trim_start();
            for (open, close) in [("<think>", "</think>"), ("<thinking>", "</thinking>")] {
                if let Some(tail) = start.strip_prefix(open) {
                    self.closing = Some(close);
                    rest = tail;
                    break;
                }
                if open.starts_with(start) && body.len() < 128 {
                    self.pending = body;
                    return String::new();
                }
            }
        }
        if let Some(close) = self.closing {
            if let Some((reason, answer)) = rest.split_once(close) {
                self.visible += reason;
                self.closing = None;
                self.answered = true;
                return answer.to_owned();
            }
            let hold = (1..close.len())
                .rev()
                .find(|n| rest.ends_with(&close[..*n]))
                .unwrap_or(0);
            self.visible += &rest[..rest.len() - hold];
            self.pending = rest[rest.len() - hold..].to_owned();
            return String::new();
        }
        self.answered = true;
        body
    }
    pub(super) fn finish(&mut self) -> String {
        let tail = std::mem::take(&mut self.pending);
        if self.closing.is_some() {
            self.visible += &tail;
            String::new()
        } else {
            tail
        }
    }

    fn section(&mut self, key: (u64, u64), text: &str, delta: bool) {
        if text.is_empty() {
            return;
        }
        if self.sections.insert(key) {
            if self.sections.len() > 1 {
                self.visible.push_str("\n\n");
            }
        } else if !delta {
            return;
        }
        self.visible.push_str(text);
    }
    fn summary(&mut self, index: u64, item: &V) {
        if item["type"] == "reasoning"
            && let Some(parts) = item["summary"].as_array()
        {
            for (i, part) in parts.iter().enumerate() {
                self.section((index, i as u64), &readable(part), false);
            }
        }
    }
    pub(super) fn responses(&mut self, v: &V) {
        let index = v["output_index"].as_u64().unwrap_or(0);
        let key = (index, v["summary_index"].as_u64().unwrap_or(0));
        match v["type"].as_str().unwrap_or("") {
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.section(key, v["delta"].as_str().unwrap_or(""), true)
            }
            "response.reasoning_summary_text.done" | "response.reasoning_text.done" => {
                self.section(key, v["text"].as_str().unwrap_or(""), false)
            }
            "response.reasoning_summary_part.done" => {
                self.section(key, &readable(&v["part"]), false)
            }
            "response.output_item.done" => self.summary(index, &v["item"]),
            "response.completed" => {
                if let Some(items) = v["response"]["output"].as_array() {
                    for (i, item) in items.iter().enumerate() {
                        self.summary(i as u64, item)
                    }
                }
            }
            _ => {}
        }
    }
}

// Claude 5 families can bind thinking to prior messages. Older manual
// extended-thinking tool loops require the original signed assistant blocks.
pub(super) fn claude_five(name: &str) -> bool {
    ["opus-5", "sonnet-5", "haiku-5", "fable-5", "mythos-5"]
        .iter()
        .any(|s| name.contains(s))
}

// Opt in where supported. Copilot's Chat endpoint, including Claude models,
// uses reasoning_effort and its own signed fields, never native Messages knobs.
pub(super) fn request(w: Wire, model: &str, info: &V, body: &mut V) -> bool {
    let name = model.to_ascii_lowercase().replace('.', "-");
    match w {
        Responses
            if body["reasoning"]["effort"] != "none"
                && info["supports_reasoning_summaries"] != false
                && (info["supports_reasoning_summaries"] == true
                    || body["reasoning"]["effort"].is_string()
                    || ["gpt-5", "gpt-6", "o3", "o4"]
                        .iter()
                        .any(|s| name.starts_with(s))) =>
        {
            body["reasoning"]["summary"] = json!("auto");
        }
        Google
            if body["request"]["generationConfig"]["thinkingConfig"].is_object()
                || name.contains("thinking")
                || name.starts_with("gemini-2-5")
                || name.starts_with("gemini-3")
                || name.contains("claude-opus-5") =>
        {
            let config = &mut body["request"]["generationConfig"]["thinkingConfig"];
            if name.starts_with("claude") {
                let budget = config["thinkingBudget"].as_u64().unwrap_or(10000);
                *config = json!({"include_thoughts":true,"thinking_budget":budget});
            } else {
                config["includeThoughts"] = json!(true);
            }
        }
        Claude if name.starts_with("claude-") => {
            if claude_five(&name)
                || ["opus-4-6", "opus-4-7", "opus-4-8", "sonnet-4-6"]
                    .iter()
                    .any(|s| name.contains(s))
            {
                body["thinking"] = json!({"type":"adaptive","display":"summarized"});
            } else if body["output_config"]["effort"].is_string()
                && body["max_tokens"].as_u64().unwrap_or(0) > 2048
            {
                let budget = (body["max_tokens"].as_u64().unwrap() / 2).min(8192);
                body["thinking"] = json!({"type":"enabled","budget_tokens":budget});
            } else {
                return false;
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_tagged_local_output_at_every_split() {
        for tag in ["think", "thinking"] {
            let input = format!("<{tag}>Read λ</{tag}>Answer with literal `<think>`");
            for (at, _) in input.char_indices() {
                let mut t = Thinking::default();
                let mut answer = t.chat(&json!({"content":&input[..at]}));
                answer += &t.chat(&json!({"content":&input[at..]}));
                answer += &t.finish();
                assert_eq!(answer, "Answer with literal `<think>`");
                assert_eq!(t.visible, "Read λ");
            }
        }
    }

    #[test]
    fn copilot_claude_chunked_reasoning_stays_separate_from_signed_replay() {
        let mut d = Decoder::default();
        for delta in [
            json!({"reasoning_text":"Check ","reasoning_opaque":"sig-"}),
            json!({"reasoning_text":"paths","reasoning_content":"paths","reasoning_opaque":"part2"}),
            json!({"content":"One moment."}),
        ] {
            d.feed(Chat, &json!({"chunk":{"choices":[{"delta":delta}]}}))
                .unwrap();
        }
        assert_eq!(d.text, "One moment.");
        assert_eq!(d.thinking.visible, "Check paths");
        assert_eq!(d.replay.fields["reasoning_opaque"], "sig-part2");
        assert_eq!(d.replay.fields["reasoning_text"], "Check paths");
        for field in [
            "reasoning",
            "reasoning_content",
            "thinking",
            "reasoning_text",
        ] {
            let mut d = Decoder::default();
            let delta = json!({(field):"Visible","content":"Done."});
            assert_eq!(
                d.feed(Chat, &json!({"choices":[{"delta":delta}]})).unwrap(),
                "Done."
            );
            assert_eq!(d.thinking.visible, "Visible");
        }
    }

    #[tokio::test]
    async fn signed_copilot_chat_tool_round_is_replayed_once_and_not_saved() {
        use crate::test_provider::*;
        let (_dir, app, listener) = setup().await;
        let (tx, mut rx) = channel();
        let server = async {
            let mut first = call("id-one", "todo_read", json!({}));
            first["reasoning_text"] = json!("Display this");
            first["reasoning_opaque"] = json!("signature-marker");
            respond(&listener, first, 200).await;
            let rejected = respond(
                &listener,
                json!({"error":{"message":"Temporarily unavailable"}}),
                400,
            )
            .await;
            let second = respond(&listener, json!({"content":"Done."}), 200).await;
            assert_eq!(second, rejected);
            let turns = second["messages"].as_array().unwrap();
            let assistant = turns.iter().find(|m| m["role"] == "assistant").unwrap();
            assert_eq!(assistant["reasoning_opaque"], "signature-marker");
            assert_eq!(assistant["reasoning_text"], "Display this");
            assert_eq!(assistant["tool_calls"][0]["id"], "id-one");
            assert_eq!(turns.last().unwrap()["tool_call_id"], "id-one");
            assert_eq!(second.to_string().matches("signature-marker").count(), 1);
        };
        let (result, ()) = tokio::join!(app.turn("Inspect".into(), None, tx), server);
        assert_eq!(result.unwrap(), "Done.");
        let mut events = vec![];
        while let Ok(e) = rx.try_recv() {
            match e {
                Event::Thinking(t) | Event::Text(t) => events.push(t),
                Event::Tool(name, _) => events.push(name),
                _ => {}
            }
        }
        assert_eq!(events, ["Display this", "todo_read", "Done."]);
        let session = json!(app.store.session(&app.session).unwrap()).to_string();
        assert!(!session.contains("Display this") && !session.contains("signature-marker"));
    }

    #[test]
    fn responses_summary_events_do_not_duplicate_or_show_ciphertext() {
        let mut d = Decoder::default();
        let item = json!({"type":"reasoning","summary":[{"type":"summary_text","text":"First"},{"type":"summary_text","text":"Second"}],"encrypted_content":"ciphertext"});
        for v in [
            json!({"type":"response.reasoning_summary_text.delta","delta":"Fi"}),
            json!({"type":"response.reasoning_summary_text.delta","delta":"rst"}),
            json!({"type":"response.reasoning_summary_text.done","text":"First"}),
            json!({"type":"response.output_item.done","item":item}),
            json!({"type":"response.output_text.delta","delta":"Reply"}),
            json!({"type":"response.completed","response":{"output":[item]}}),
        ] {
            d.feed(Responses, &v).unwrap();
        }
        assert_eq!(d.thinking.visible, "First\n\nSecond");
        assert_eq!(d.text, "Reply");
        assert_eq!(d.replay.blocks[0]["encrypted_content"], "ciphertext");
    }
    #[test]
    fn native_blocks_exclude_signatures_and_redactions() {
        let mut d = Decoder::default();
        for v in [
            json!({"type":"content_block_start","content_block":{"type":"thinking","thinking":"Plan "}}),
            json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"A"}}),
            json!({"type":"content_block_delta","delta":{"signature":"marker"}}),
            json!({"type":"content_block_start","content_block":{"type":"redacted_thinking","data":"hidden"}}),
            json!({"type":"content_block_delta","delta":{"text":"Reply"}}),
        ] {
            d.feed(Claude, &v).unwrap();
        }
        assert_eq!(d.thinking.visible, "Plan A");
        assert_eq!(d.text, "Reply");
        assert_eq!(d.replay.blocks[0]["signature"], "marker");
        let mut g = Decoder::default();
        g.feed(
            Google,
            &json!({"response":{"candidates":[{"content":{"parts":[
            {"thought":true,"text":"Plan","thoughtSignature":"private"},
            {"text":"Answer","thoughtSignature":"private"}]}}]}}),
        )
        .unwrap();
        assert_eq!(g.thinking.visible, "Plan");
        assert_eq!(g.text, "Answer");
        let mut t = Thinking::default();
        assert_eq!(t.chat(&json!({"content":[{"type":"text","text":"Reply"},{"type":"reasoning","summary":[{"type":"summary_text","text":"Plan"}]},{"type":"redacted_thinking","data":"hidden"}],"reasoning_text":"Plan","reasoning_opaque":"hidden"})), "Reply");
        assert_eq!(t.visible, "Plan");
    }
    #[test]
    fn provider_routes_respect_copilot_endpoint_selection() {
        for provider in ["openai", "azure", "ollama", "copilot"] {
            assert!(protocol(provider, "", &V::Null) == Chat);
        }
        for provider in ["chatgpt", "responses"] {
            assert!(protocol(provider, "", &V::Null) == Responses);
        }
        assert!(protocol("anthropic", "", &V::Null) == Claude);
        assert!(protocol("antigravity", "", &V::Null) == Google);
        let dual = json!({"supported_endpoints":["/chat/completions","/responses"]});
        assert!(protocol("copilot", "", &dual) == Chat);
        assert!(protocol("copilot", "responses", &dual) == Responses);
        let single = json!({"supported_endpoints":["/responses"]});
        assert!(protocol("copilot", "", &single) == Responses);
        assert!(protocol("copilot", "chat", &single) == Chat);
    }
    #[test]
    fn display_options_are_specific_to_the_wire_protocol() {
        let mut b = json!({"reasoning_effort":"high"});
        assert!(!request(Chat, "claude-opus-5.5", &V::Null, &mut b));
        assert_eq!(b, json!({"reasoning_effort":"high"}));
        assert!(!request(Responses, "gpt-4.1", &V::Null, &mut b));
        assert!(!request(
            Responses,
            "gpt-5",
            &json!({"supports_reasoning_summaries":false}),
            &mut b
        ));
        assert!(request(Responses, "gpt-5", &V::Null, &mut b));
        assert_eq!(b["reasoning"]["summary"], "auto");
        assert!(request(Claude, "claude-opus-4-6", &V::Null, &mut b));
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert!(request(Google, "gemini-3-pro", &V::Null, &mut b));
        assert_eq!(
            b["request"]["generationConfig"]["thinkingConfig"]["includeThoughts"],
            true
        );
        assert!(request(
            Google,
            "claude-sonnet-4-6-thinking",
            &V::Null,
            &mut b
        ));
        assert_eq!(
            b["request"]["generationConfig"]["thinkingConfig"]["include_thoughts"],
            true
        );
    }
}
