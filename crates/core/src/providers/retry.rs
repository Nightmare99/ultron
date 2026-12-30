//! Only retry the HTTP handshake. A successful response belongs to the SSE
//! decoder even if the stream later fails or a tool call is incomplete.
use super::*;
use reqwest::{RequestBuilder, Response, header::RETRY_AFTER};

// Only touch the image blocks Ultron encoded. Tool text, pasted data URIs
// in prose and signed assistant fields must be replayed byte for byte.
fn image_urls(wire: Wire, body: &mut V) -> impl Iterator<Item = &mut V> {
    let key = if wire == Responses {
        "input"
    } else {
        "messages"
    };
    body.get_mut(key)
        .and_then(V::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "user")
        .flat_map(|m| {
            m.get_mut("content")
                .and_then(V::as_array_mut)
                .into_iter()
                .flatten()
        })
        .filter_map(|block| match block["type"].as_str()? {
            "image_url" => block.pointer_mut("/image_url/url"),
            "input_image" => block.get_mut("image_url"),
            _ => None,
        })
        .filter(|url| url.as_str().is_some_and(|s| s.starts_with(PNG_PREFIX)))
}

// Signal a single rebuild to the completion loop, before any SSE or tool work.
#[derive(Debug)]
pub(super) struct LongRequest;
impl std::fmt::Display for LongRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Copilot rejected a long request (400 Bad Request)")
    }
}
impl std::error::Error for LongRequest {}

const PNG_PREFIX: &str = "data:image/png;base64,";

fn shrink_previews(wire: Wire, body: &mut V) -> Result<bool> {
    let mut changed = false;
    for url in image_urls(wire, body) {
        let Some(data) = url.as_str().and_then(|s| s.strip_prefix(PNG_PREFIX)) else {
            continue;
        };
        let (_, preview) = vision::prepare(&STANDARD.decode(data)?, 384)?;
        if preview.len() < data.len() {
            *url = V::String(format!("{PNG_PREFIX}{preview}"));
            changed = true;
        }
    }
    Ok(changed)
}

fn retries(provider: &str, status: u16, reason: &str) -> u8 {
    if matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 529) {
        return 2;
    }
    if status != 400 || compaction::overflow(reason) {
        return 0;
    }
    let reason = reason
        .replace(['_', '-'], " ")
        .replace("invalid request error", "");
    let has = |words: &[&str]| words.iter().any(|word| reason.contains(word));
    if has(&[
        "temporarily",
        "try again",
        "overload",
        "server error",
        "service unavailable",
        "upstream timeout",
        "timed out",
        "rate limit",
    ]) {
        return 2;
    }
    // Copilot sometimes returns just "Bad Request". Give this one more
    // chance without repeatedly submitting known validation failures.
    if provider == "copilot"
        && !has(&[
            "invalid",
            "unsupported",
            "not supported",
            "not found",
            "not available",
            "not enabled",
            "not allowed",
            "unknown model",
            "missing",
            "required",
            "must ",
            "expected ",
            "malformed",
            "unauthorized",
            "forbidden",
            "permission",
            "signature",
            "policy",
            "billing",
            "quota",
            "parameter",
            "schema",
        ])
    {
        return 1;
    }
    0
}

fn delay(attempt: u8, after: Option<u64>) -> Option<Duration> {
    // A long provider cooldown is more useful to the user than a stalled turn.
    if after.is_some_and(|s| s > 30) {
        return None;
    }
    Some(Duration::from_millis(500 << attempt).max(Duration::from_secs(after.unwrap_or(0))))
}

fn request_id(headers: &reqwest::header::HeaderMap) -> Option<&str> {
    [
        "x-github-request-id",
        "x-request-id",
        "request-id",
        "x-ms-request-id",
        "apim-request-id",
    ]
    .iter()
    .filter_map(|key| headers.get(*key)?.to_str().ok())
    .find(|id| {
        (1..=80).contains(&id.len())
            && (id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'-'))
                || id
                    .strip_prefix("req_")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())))
    })
}

// A rejection of a previous block is distinct from a provider that does not
// support the optional thinking setting for the *next* response.
fn claude_rejection(lower: &str) -> Option<&'static str> {
    if lower.contains("prefix_binding_mismatch")
        || lower.contains("bound to a different conversation")
        || lower.contains("prefix_mismatch_behavior")
    {
        Some("thinking_prefix")
    } else if lower.contains("reasoning_opaque")
        || (lower.contains("thinking") || lower.contains("reasoning"))
            && (lower.contains("signature") || lower.contains("cannot be modified"))
    {
        Some("thinking_signature")
    } else if lower.contains("tool_use_id") || lower.contains("tool_result") {
        Some("tool_pair")
    } else {
        None
    }
}

fn remove_claude_thinking(body: &mut V, wire: Wire) -> bool {
    let mut removed = false;
    for message in body["messages"].as_array_mut().into_iter().flatten() {
        if message["role"] != "assistant" {
            continue;
        }
        if wire == Chat {
            for key in CHAT_REASONING {
                removed |= message.as_object_mut().unwrap().remove(key).is_some();
            }
        } else if let Some(parts) = message["content"].as_array_mut() {
            let len = parts.len();
            parts.retain(|block| {
                !matches!(
                    block["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                )
            });
            removed |= parts.len() != len;
        }
    }
    removed
}

// Never print raw provider bodies, which may include input, signatures or
// credentials. Machine-readable error names and parameter paths are useful
// when diagnosing a persistent rejection.
fn diagnostic(raw: &str) -> String {
    let parsed: V = serde_json::from_str(raw).unwrap_or_default();
    let error = parsed.get("error").unwrap_or(&parsed);
    let field = |key: &str| {
        error[key].as_str().filter(|s| {
            !s.is_empty()
                && s.len() <= 72
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-[]".contains(&b))
        })
    };
    let mut parts = Vec::new();
    if let Some(code) = field("code")
        .or_else(|| field("type"))
        .or_else(|| field("status"))
    {
        parts.push(code);
    }
    if let Some(param) = field("param") {
        parts.push(param);
    } else {
        let lower = raw.to_ascii_lowercase();
        if let Some(&topic) = [
            "reasoning_effort",
            "reasoning_opaque",
            "thinking signature",
            "tool_call_id",
            "tool_calls",
            "max_tokens",
            "temperature",
            "unsupported model",
            "model not found",
            "invalid model",
            "rate limit",
        ]
        .iter()
        .find(|s| lower.contains(**s))
        {
            parts.push(topic);
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" · {}", parts.join(" · "))
    }
}

impl Model {
    pub(super) async fn open_stream(
        &self,
        req: RequestBuilder,
        mut body: V,
        wire: Wire,
        info: &V,
        summary: bool,
    ) -> Result<Response> {
        let visible = !summary && self.turn.progress.is_none();
        // Save only the optional field. Cloning a serialized reqwest body
        // shares its bytes, even for requests with multiple images.
        let mut fallback = if visible {
            let previous = match wire {
                Responses => body["reasoning"].clone(),
                Google => body["request"]["generationConfig"].clone(),
                _ => V::Null,
            };
            thinking::request(wire, &self.name, info, &mut body).then_some(previous)
        } else {
            None
        };
        let vision = match wire {
            Chat | Responses => image_urls(wire, &mut body).next().is_some(),
            Claude => body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|msg| {
                    msg["content"]
                        .as_array()
                        .is_some_and(|parts| parts.iter().any(|p| p["type"] == "image"))
                }),
            Google => body["request"]["contents"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|msg| {
                    msg["parts"]
                        .as_array()
                        .is_some_and(|parts| parts.iter().any(|p| p.get("inlineData").is_some()))
                }),
        };
        let copilot_vision = self.provider == "copilot" && vision;
        let req = if copilot_vision {
            req.header("Copilot-Vision-Request", "true")
        } else {
            req
        };
        let mut request = req.json(&body);
        let mut attempt = 0;
        let mut sent = 0;
        loop {
            sent += 1;
            let mut next = request.try_clone();
            let (reason, wait) = match request.send().await {
                Ok(res) if res.status().is_success() => return Ok(res),
                Ok(mut res) => {
                    let status = res.status();
                    let code = status.as_u16();
                    let after = res
                        .headers()
                        .get(RETRY_AFTER)
                        .and_then(|s| s.to_str().ok())
                        .and_then(|s| s.trim().parse().ok());
                    let mut bytes = Vec::new();
                    while let Ok(Some(chunk)) = res.chunk().await {
                        bytes.extend_from_slice(&chunk[..chunk.len().min(8192 - bytes.len())]);
                        if bytes.len() == 8192 {
                            break;
                        }
                    }
                    let raw = String::from_utf8_lossy(&bytes);
                    let lower = raw.to_ascii_lowercase();
                    let request_id = request_id(res.headers());
                    let copilot_claude =
                        wire == Chat && self.provider == "copilot" && self.prefix_bound_thinking();
                    let claude_issue =
                        if (wire == Claude || copilot_claude) && matches!(code, 400 | 422) {
                            claude_rejection(&lower)
                        } else {
                            None
                        };
                    let category = if code == 413 || compaction::overflow(&lower) {
                        "context_limit"
                    } else if let Some(issue) = claude_issue {
                        issue
                    } else if matches!(code, 401 | 403) {
                        "credentials"
                    } else if code == 429 {
                        "rate_limit"
                    } else if code >= 500 {
                        "upstream"
                    } else if retries(&self.provider, code, &lower) == 1 {
                        "opaque"
                    } else {
                        "rejected"
                    };
                    self.turn.log("WARNING",&format!("http.rejected status={code} reason={category} attempt={sent} vision={vision} request_id={}",request_id.unwrap_or("-")));
                    if code == 413 || matches!(code, 400 | 422) && compaction::overflow(&lower) {
                        bail!("Provider context length exceeded ({status})")
                    }
                    // Recover once if a gateway rejects a signed prefix we
                    // thought was valid. Never execute the tools again or
                    // disable adaptive thinking on the fresh response.
                    if matches!(claude_issue, Some("thinking_prefix" | "thinking_signature"))
                        && body["thinking"]["type"] != "enabled"
                        && remove_claude_thinking(&mut body, wire)
                    {
                        self.clear_replay(category);
                        fallback = None;
                        request = next.context("Cannot rebuild provider request")?.json(&body);
                        continue;
                    }
                    if claude_issue.is_none()
                        && matches!(code, 400 | 403 | 422)
                        && ["summary", "summaries", "thinking", "thoughts"]
                            .iter()
                            .any(|word| lower.contains(word))
                        && let Some(previous) = fallback.take()
                    {
                        let (parent, key) = match wire {
                            Responses => (&mut body, "reasoning"),
                            Google => (&mut body["request"], "generationConfig"),
                            Claude => (&mut body, "thinking"),
                            Chat => unreachable!(),
                        };
                        if previous.is_null() {
                            parent.as_object_mut().unwrap().remove(key);
                        } else {
                            parent[key] = previous;
                        }
                        self.turn
                            .log("INFO", "http.fallback reason=thinking_option");
                        request = next.context("Cannot rebuild provider request")?.json(&body);
                        continue;
                    }
                    let mut limit = retries(&self.provider, code, &lower);
                    // A generic Copilot 400 carries no reliable cause. For a
                    // long conversation spend its one retry on a smaller
                    // checkpoint and previews, never the identical payload.
                    if !summary && limit == 1 {
                        let checkpoint = self.turn.checkpoint.lock().unwrap();
                        if checkpoint.reduced {
                            limit = 0;
                        } else if checkpoint.reducible {
                            return Err(LongRequest.into());
                        }
                    }
                    let image_size_error = lower.contains("image")
                        && ["too large", "exceed", "dimensions", "size limit"]
                            .iter()
                            .any(|s| lower.contains(s));
                    let smaller = copilot_vision
                        && attempt == 0
                        && matches!(code, 400 | 422)
                        && (limit == 1 || image_size_error)
                        && shrink_previews(wire, &mut body)?;
                    if smaller {
                        next = next.map(|r| r.json(&body));
                        limit = 1;
                    }
                    let Some(wait) = delay(attempt, after).filter(|_| attempt < limit) else {
                        let cooldown = after
                            .filter(|_| limit > 0)
                            .map(|s| format!(" · retry after {s}s"))
                            .unwrap_or_default();
                        let mut detail = String::new();
                        if let Some(issue) = claude_issue {
                            detail.push_str(match issue {
                                "thinking_prefix" => {
                                    " · thinking belongs to a different conversation prefix"
                                }
                                "thinking_signature" => " · rejected thinking signature",
                                _ => " · check tool calls and results",
                            });
                        }
                        if code == 400
                            && self.provider == "copilot"
                            && !summary
                            && self.turn.checkpoint.lock().unwrap().reduced
                        {
                            detail.push_str(" · smaller request also rejected");
                        }
                        if (self.provider == "copilot" || wire == Claude)
                            && matches!(code, 400 | 422)
                            && let Some(id) = request_id
                        {
                            detail.push_str(&format!(" · request {id}"));
                        }
                        bail!(
                            "{} rejected request ({status}){}{cooldown}{detail}",
                            self.provider,
                            diagnostic(&raw)
                        )
                    };
                    let reason = if smaller {
                        format!("{status} · smaller image preview")
                    } else {
                        status.to_string()
                    };
                    (reason, wait)
                }
                Err(e) if (e.is_timeout() || e.is_connect()) && attempt < 2 => {
                    let reason = if e.is_timeout() {
                        "request timed out"
                    } else {
                        "connection failed"
                    };
                    (reason.to_owned(), delay(attempt, None).unwrap())
                }
                Err(e) => return Err(e.without_url().into()),
            };
            request = next.context("Cannot repeat provider request")?;
            attempt += 1;
            self.turn.log(
                "WARNING",
                &format!(
                    "http.retry attempt={attempt} delay_ms={} reason={}",
                    wait.as_millis(),
                    logging::identifier(&reason)
                ),
            );
            if visible {
                self.turn.emit(Event::Notice(format!(
                    "{} · {reason} · retry {attempt} in {}s",
                    self.provider,
                    wait.as_secs_f32()
                )));
            }
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_provider::*;

    #[test]
    fn foundry_and_anthropic_diagnostics_use_only_recognized_request_ids() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-request-id", "Bearer SECRET".parse().unwrap());
        assert_eq!(request_id(&headers), None);
        headers.insert("x-ms-request-id", "0abc-1234".parse().unwrap());
        assert_eq!(request_id(&headers), Some("0abc-1234"));
        headers.insert("request-id", "req_012XYZ".parse().unwrap());
        assert_eq!(request_id(&headers), Some("req_012XYZ"));
    }

    #[test]
    fn transient_and_permanent_rejections_have_different_budgets() {
        for code in [408, 429, 500, 502, 503, 504, 529] {
            assert_eq!(retries("copilot", code, ""), 2);
        }
        assert_eq!(retries("copilot", 400, "bad request"), 1);
        assert_eq!(retries("copilot", 400, ""), 1);
        assert_eq!(retries("openai", 400, ""), 0);
        assert_eq!(retries("copilot", 400, "upstream timeout"), 2);
        for message in [
            "invalid signature",
            "unknown model",
            "context_length_exceeded",
            "unsupported value",
            "model_not_supported",
        ] {
            assert_eq!(retries("copilot", 400, message), 0);
        }
        for code in [401, 403, 404, 413, 422] {
            assert_eq!(retries("copilot", code, "try again"), 0);
        }
        assert_eq!(delay(0, Some(4)), Some(Duration::from_secs(4)));
        assert_eq!(delay(0, Some(120)), None);
    }

    fn copilot_model(app: Backend, tx: Sender) -> Model {
        Model::new(Turn {
            app,
            tx,
            id: id(),
            progress: None,
            recording: Default::default(),
            checkpoint: Default::default(),
            evidence: Default::default(),
            images: Default::default(),
            guidance: Default::default(),
            cancel: CancellationToken::new(),
        })
        .unwrap()
    }

    #[tokio::test]
    async fn copilot_vision_retries_an_opaque_400_with_a_smaller_image_and_identical_tool_state() {
        let (_dir, mut app, listener) = setup().await;
        let url = format!("http://{}", listener.local_addr().unwrap());
        app.model = "copilot:claude-sonnet-5.6".into();
        let (tx, mut rx) = channel();
        let model = copilot_model(app, tx);
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1024, 512)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let image = format!("{PNG_PREFIX}{}", STANDARD.encode(bytes.into_inner()));
        let body = json!({"messages":[
            {"role":"assistant","reasoning_opaque":"signed","tool_calls":[{"id":"inspect"}]},
            {"role":"tool","tool_call_id":"inspect","content":"Image ready"},
            {"role":"user","content":[{"type":"image_url","image_url":{"url":image}}]}
        ]});
        let server = async {
            let (first, headers) =
                respond_with_headers(&listener, json!({"error":{"message":"Bad Request"}}), 400)
                    .await;
            assert_eq!(first, body);
            let (second, repeated) =
                respond_with_headers(&listener, json!({"content":"Success"}), 200).await;
            for h in [headers, repeated] {
                assert!(h.contains("copilot-vision-request: true"));
            }
            assert_eq!(first["messages"][0], second["messages"][0]);
            assert_eq!(first["messages"][1], second["messages"][1]);
            let uri = second["messages"][2]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap();
            let preview = image::load_from_memory(
                &STANDARD
                    .decode(uri.strip_prefix(PNG_PREFIX).unwrap())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!((preview.width(), preview.height()), (384, 192));
        };
        let req = reqwest::Client::new().post(url);
        let (response, ()) = tokio::join!(
            model.open_stream(req, body.clone(), Chat, &V::Null, false),
            server
        );
        assert_eq!(response.unwrap().status(), 200);
        assert!(matches!(rx.try_recv(),Ok(Event::Notice(text)) if text.contains("smaller image")));
        let mut input =
            json!({"input":[{"role":"user","content":[{"type":"input_image","image_url":image}]}]});
        assert!(shrink_previews(Responses, &mut input).unwrap());
        assert_ne!(input["input"][0]["content"][0]["image_url"], image);
    }

    #[tokio::test]
    async fn long_copilot_400_requests_one_rebuild_then_surfaces_a_second_rejection() {
        let (_dir, mut app, listener) = setup().await;
        app.model = "copilot:claude-sonnet-5.6".into();
        let (tx, _rx) = channel();
        let model = copilot_model(app, tx);
        let mut request = model
            .completion_request(Message::user("Continue"))
            .messages(vec![
                Message::user("x".repeat(35000)),
                Message::assistant("OK"),
            ])
            .build();
        model
            .prepare_request(&mut request, &[], &[], false)
            .await
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        for second in [false, true] {
            model.turn.checkpoint.lock().unwrap().reduced = second;
            let req = reqwest::Client::new()
                .post(&url)
                .timeout(Duration::from_secs(2));
            let (result, _) = tokio::join!(
                model.open_stream(req, json!({}), Chat, &V::Null, false),
                respond(
                    &listener,
                    json!({"error":{"message":"Bad Request","type":"invalid_request_error"}}),
                    400
                )
            );
            let error = result.unwrap_err();
            assert_eq!(error.is::<LongRequest>(), !second);
            assert_eq!(
                error.to_string().contains("smaller request also rejected"),
                second
            );
            assert!(error.to_string().contains("400"));
        }
    }

    #[tokio::test]
    async fn opaque_copilot_rejection_retries_only_once() {
        let (_dir, mut app, listener) = setup().await;
        let url = format!("http://{}", listener.local_addr().unwrap());
        app.model = "copilot:claude-sonnet-5.6".into();
        let (tx, mut rx) = channel();
        let model = copilot_model(app, tx);
        let req = reqwest::Client::new()
            .post(url)
            .timeout(Duration::from_secs(3));
        let body = json!({"model":model.name,"messages":[{"role":"user","content":"hello"}]});
        let server = async {
            for _ in 0..2 {
                let (actual, headers) = respond_with_headers(
                    &listener,
                    json!({"error":{"message":"Bad Request"}}),
                    400,
                )
                .await;
                assert_eq!(actual, body);
                assert!(!headers.contains("copilot-vision-request"));
            }
        };
        let (result, ()) = tokio::join!(
            model.open_stream(req, body.clone(), Chat, &V::Null, false),
            server
        );
        let message = result.unwrap_err().to_string();
        assert!(
            message.contains("copilot") && message.contains("400"),
            "{message}"
        );
        assert!(matches!(rx.try_recv(), Ok(Event::Notice(_))));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn validation_error_is_concise_and_not_retried() {
        let (_dir, app, listener) = setup().await;
        let (tx, mut rx) = channel();
        let error = json!({"error":{"code":"unsupported_parameter", "param":"reasoning_effort",
            "message":"Invalid parameter. Do not echo this secret."}});
        let (result, _) = tokio::join!(
            app.turn("Hello".into(), None, tx),
            respond(&listener, error, 400)
        );
        let message = format!("{:#}", result.unwrap_err());
        assert_eq!(
            message,
            "ollama rejected request (400 Bad Request) · unsupported_parameter · reasoning_effort"
        );
        while let Ok(event) = rx.try_recv() {
            assert!(!matches!(event, Event::Notice(_)));
        }
    }

    #[tokio::test]
    async fn interrupt_during_backoff_stops_the_request() {
        let (_dir, app, listener) = setup().await;
        let (tx, mut rx) = channel();
        let server = async {
            respond(&listener, V::Null, 503).await;
            while let Some(event) = rx.recv().await {
                if matches!(event, Event::Notice(_)) {
                    app.interrupt();
                    return;
                }
            }
            panic!("No retry notice");
        };
        let (result, ()) = tokio::join!(app.turn("Wait".into(), None, tx), server);
        assert_eq!(result.unwrap_err().to_string(), "Interrupted");
    }
}
