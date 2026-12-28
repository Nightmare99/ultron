//! Only retry the HTTP handshake. A successful response belongs to the SSE
//! decoder even if the stream later fails or a tool call is incomplete.
use super::*;
use reqwest::{RequestBuilder, Response, header::RETRY_AFTER};

fn retries(provider: &str, status: u16, reason: &str) -> u8 {
    if matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 529) {
        return 2;
    }
    if status != 400 || compaction::overflow(reason) {
        return 0;
    }
    let has = |words: &[&str]| words.iter().any(|word| reason.contains(word));
    if has(&[
        "temporarily",
        "try again",
        "overload",
        "server_error",
        "internal server error",
        "service unavailable",
        "upstream timeout",
        "timed out",
        "rate_limit",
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
            "not_found",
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
        let mut request = req.json(&body);
        let mut attempt = 0;
        loop {
            let next = request.try_clone();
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
                    if code == 413 || matches!(code, 400 | 422) && compaction::overflow(&lower) {
                        bail!("Provider context length exceeded ({status})")
                    }
                    if matches!(code, 400 | 403 | 422)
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
                        request = next.context("Cannot rebuild provider request")?.json(&body);
                        continue;
                    }
                    let limit = retries(&self.provider, code, &lower);
                    let Some(wait) = delay(attempt, after).filter(|_| attempt < limit) else {
                        let cooldown = after
                            .filter(|_| limit > 0)
                            .map(|s| format!(" · retry after {s}s"))
                            .unwrap_or_default();
                        bail!(
                            "{} rejected request ({status}){}{cooldown}",
                            self.provider,
                            diagnostic(&raw)
                        )
                    };
                    (status.to_string(), wait)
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
        ] {
            assert_eq!(retries("copilot", 400, message), 0);
        }
        for code in [401, 403, 404, 413, 422] {
            assert_eq!(retries("copilot", code, "try again"), 0);
        }
        assert_eq!(delay(0, Some(4)), Some(Duration::from_secs(4)));
        assert_eq!(delay(0, Some(120)), None);
    }

    #[tokio::test]
    async fn opaque_copilot_rejection_retries_only_once() {
        let (_dir, mut app, listener) = setup().await;
        let url = format!("http://{}", listener.local_addr().unwrap());
        app.model = "copilot:claude-sonnet-5.6".into();
        let (tx, mut rx) = channel();
        let model = Model::new(Turn {
            app,
            tx,
            id: id(),
            progress: None,
            followups: Default::default(),
            evidence: Default::default(),
            images: Default::default(),
            guidance: Default::default(),
            cancel: CancellationToken::new(),
        })
        .unwrap();
        let req = reqwest::Client::new()
            .post(url)
            .timeout(Duration::from_secs(3));
        let body = json!({"model":model.name,"messages":[{"role":"user","content":"hello"}]});
        let server = async {
            for _ in 0..2 {
                assert_eq!(
                    respond(&listener, json!({"error":{"message":"Bad Request"}}), 400).await,
                    body
                );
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
