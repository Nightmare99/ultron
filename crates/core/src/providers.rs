//! Rig drives the multi-turn/tool loop. Each completion consumes the provider
//! SSE stream here so UI events and final Rig messages share one decoder.
mod retry;
mod thinking;
use super::*;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use rig::{
    completion::{CompletionError, CompletionModel, CompletionRequest, CompletionResponse, Usage},
    message::{DocumentSourceKind, ToolResultContent},
    streaming::StreamingCompletionResponse,
};
use std::env::var;

#[derive(Clone)]
pub(super) struct Model {
    pub(super) turn: Turn,
    // Signed and encrypted provider state is valid only for this model's
    // live tool round. Keep it out of transcript, disk, and frontend events.
    replay: Arc<Mutex<BTreeMap<String, Replay>>>,
    provider: String,
    name: String,
}
#[derive(Clone, Copy, PartialEq)]
enum Wire {
    Chat,
    Responses,
    Claude,
    Google,
}
use Wire::*;

fn protocol(provider: &str, endpoint: &str, info: &V) -> Wire {
    match provider {
        "chatgpt" | "responses" => Responses,
        "copilot" if endpoint == "responses" => Responses,
        "copilot" if endpoint == "chat" => Chat,
        "copilot"
            if info["supported_endpoints"].as_array().is_some_and(|a| {
                a.iter().any(|s| s == "/responses") && !a.iter().any(|s| s == "/chat/completions")
            }) =>
        {
            Responses
        }
        "anthropic" => Claude,
        "antigravity" => Google,
        _ => Chat,
    }
}

impl CompletionModel for Model {
    type Client = Self;
    type Response = ();
    type StreamingResponse = ();
    fn make(client: &Self, model: impl Into<String>) -> Self {
        Self {
            name: model.into(),
            ..client.clone()
        }
    }
    async fn completion(
        &self,
        request: CompletionRequest,
    ) -> Result<CompletionResponse<()>, CompletionError> {
        self.complete(request)
            .await
            .map_err(|e| CompletionError::ProviderError(format!("{e:#}")))
    }
    async fn stream(
        &self,
        _: CompletionRequest,
    ) -> Result<StreamingCompletionResponse<()>, CompletionError> {
        Err(CompletionError::ProviderError(
            "Streaming is delivered through the Ultron event channel".into(),
        ))
    }
}
impl Model {
    pub fn new(turn: Turn) -> Result<Self> {
        let a = &turn.app;
        let target = a.settings.models.get(&a.model).unwrap_or(&a.model);
        let (provider, name) = target.split_once(':').unwrap_or(("openai", target));
        ensure!(!name.is_empty(), "Specify provider:model");
        Ok(Self {
            replay: Default::default(),
            provider: provider.into(),
            name: name.into(),
            turn,
        })
    }
    // Rig holds the same CompletionModel for the entire tool loop. Resolve
    // the live choice per inference, sharing only the turn and checkpoint.
    fn for_request(&self) -> Result<std::borrow::Cow<'_, Self>> {
        use std::borrow::Cow;
        if self.turn.progress.is_some() {
            return Ok(Cow::Borrowed(self));
        }
        let name = self.turn.app.next_model();
        let previous = self.turn.active_model();
        let model = if name == self.turn.app.model {
            Cow::Borrowed(self)
        } else {
            let mut turn = self.turn.clone();
            turn.app.model = name.clone();
            let mut model = Self::new(turn)?;
            model.replay = self.replay.clone();
            Cow::Owned(model)
        };
        if previous != name {
            // Only the plain Rig exchange is portable. The next provider
            // measures context and accounts for usage with its own options.
            self.clear_replay("model_change");
            self.turn.app.shared.context_tokens.lock().unwrap().take();
            self.turn.recording.lock().unwrap().model = Some(name.clone());
            model.turn.log(
                "INFO",
                &format!("model.applied previous={}", logging::identifier(&previous)),
            );
            model.turn.emit(Event::ModelChanged(name));
        }
        Ok(model)
    }
    async fn complete(&self, request: CompletionRequest) -> Result<CompletionResponse<()>> {
        let images = std::mem::take(&mut *self.turn.images.lock().unwrap());
        // Take one batch for this inference, including any HTTP retries.
        let mut followups = if let Some(p) = &self.turn.progress {
            let mut progress = p.lock().unwrap();
            progress.check()?;
            progress.preview.clear();
            progress.take_instructions()
        } else if !request.tools.is_empty() {
            self.turn.take_followups()
        } else {
            vec![]
        };
        // A background tool has already returned its job ID. Notify its
        // owner on the next inference, independently of editable follow-ups.
        if !request.tools.is_empty() {
            followups.extend(
                self.turn
                    .app
                    .shared
                    .shell_stops
                    .lock()
                    .unwrap()
                    .drain(..)
                    .map(|id| {
                        Message::user(format!("Background job {id} was terminated by user."))
                    }),
            );
        }
        // Drain the queue before taking the selection snapshot. A message
        // submitted after a switch cannot go to the previous model.
        let mut model = self.for_request()?;
        let mut r = request.clone();
        model
            .prepare_request(&mut r, &images, &followups, false)
            .await?;
        // Summarizing can take minutes. If the user switched meanwhile,
        // reuse the new checkpoint and size it for the destination once.
        if model.turn.progress.is_none() && self.turn.app.next_model() != model.turn.app.model {
            model = self.for_request()?;
            r = request.clone();
            model
                .prepare_request(&mut r, &images, &followups, false)
                .await?;
        }
        let result = match model.send(r, false).await {
            Err(e) if e.is::<retry::LongRequest>() || compaction::overflow(&e.to_string()) => {
                model.turn.log(
                    "WARNING",
                    if e.is::<retry::LongRequest>() {
                        "context.retry reason=opaque_400"
                    } else {
                        "context.retry reason=context_limit"
                    },
                );
                if model.turn.progress.is_none() {
                    let notice = if e.is::<retry::LongRequest>() {
                        "Copilot rejected a long request (400). Retrying with less history…"
                    } else {
                        "Context limit reached. Retrying with a smaller request…"
                    };
                    model.turn.emit(Event::Notice(notice.into()));
                }
                let mut retry = request;
                model
                    .prepare_request(&mut retry, &images, &followups, true)
                    .await?;
                model.send(retry, false).await
            }
            result => result,
        };
        if result.is_ok() && !followups.is_empty() {
            self.turn
                .checkpoint
                .lock()
                .unwrap()
                .commit_followups(followups);
            let mut recording = self.turn.recording.lock().unwrap();
            recording.committed = recording.followups.len();
        }
        result
    }

    // Signed reasoning is added after Rig builds the history. Measure only
    // the rounds still present, without putting private state into summaries.
    pub(super) fn replay_size(&self, history: &[Message]) -> usize {
        let replay = self.replay.lock().unwrap();
        history
            .iter()
            .filter_map(|m| {
                let Message::Assistant { content, .. } = m else {
                    return None;
                };
                content.iter().find_map(|part| match part {
                    AssistantContent::ToolCall(call) => replay.get(&call.id),
                    _ => None,
                })
            })
            .map(|r| {
                r.fields.values().map(String::len).sum::<usize>()
                    + r.blocks.iter().map(|b| b.to_string().len()).sum::<usize>()
            })
            .sum()
    }

    // Both native blocks and Copilot reasoning fields are tied to the prefix.
    // A client-written summary changes that prefix even in the retained tail.
    // Rig holds tool calls, text and results separately from this private state.
    pub(super) fn prefix_bound_thinking(&self) -> bool {
        matches!(self.provider.as_str(), "anthropic" | "copilot")
            && thinking::claude_five(&self.name.to_ascii_lowercase())
    }

    pub(super) fn clear_replay(&self, reason: &str) {
        let mut replay = self.replay.lock().unwrap();
        let blocks: usize = replay.values().map(|r| r.blocks.len()).sum();
        let fields: usize = replay.values().map(|r| r.fields.len()).sum();
        replay.clear();
        drop(replay);
        if blocks + fields > 0 {
            self.turn.log(
                "INFO",
                &format!("replay.reset reason={reason} blocks={blocks} fields={fields}"),
            );
        }
    }

    pub(super) async fn send(
        &self,
        r: CompletionRequest,
        summary: bool,
    ) -> Result<CompletionResponse<()>> {
        let started = std::time::Instant::now();
        let kind = if summary {
            "compaction"
        } else if self.turn.progress.is_some() {
            "subagent"
        } else {
            "chat"
        };
        self.turn.log(
            "DEBUG",
            &format!(
                "request.start kind={kind} messages={} tools={}",
                r.chat_history.len(),
                r.tools.len()
            ),
        );
        let result = self.send_inner(r, summary).await;
        let ms = started.elapsed().as_millis();
        match &result {
            Ok(response) => self.turn.log(
                "INFO",
                &format!(
                    "request.complete kind={kind} elapsed_ms={ms} input={} output={} cached={}",
                    response.usage.input_tokens,
                    response.usage.output_tokens,
                    response.usage.cached_input_tokens
                ),
            ),
            Err(e) => self.turn.log(
                "WARNING",
                &format!(
                    "request.failed kind={kind} elapsed_ms={ms} reason={}",
                    logging::failure(e)
                ),
            ),
        }
        result
    }

    async fn send_inner(
        &self,
        mut r: CompletionRequest,
        summary: bool,
    ) -> Result<CompletionResponse<()>> {
        // Compaction itself can consume the remainder of a child's budget.
        if let Some(progress) = &self.turn.progress {
            progress.lock().unwrap().check()?;
        }
        let app = &self.turn.app;
        let p = self.provider.as_str();
        let options = app.options();
        let mut builder = reqwest::Client::builder().connect_timeout(Duration::from_secs(20));
        if let timeout @ 1..=u64::MAX = options.timeout.unwrap_or(600) {
            builder = builder.read_timeout(Duration::from_secs(timeout));
        }
        let client = builder.build()?;
        let cache = if matches!(p, "copilot" | "antigravity" | "chatgpt") {
            auth::credentials(&app.store, p).await?
        } else {
            V::Null
        };
        let info = &cache["models"][&self.name];
        if let Some(selected) = app.settings.effort.get(&app.model) {
            ensure!(
                effort::levels(app.target(), info).contains(selected),
                "Unsupported effort {selected}. Choose /effort default or edit the model."
            );
        }
        let wire = protocol(p, &options.endpoint, info);
        let suffix = if wire == Responses {
            "responses"
        } else {
            "chat/completions"
        };
        let base = |key: &str, fallback: &str| {
            if key != "AZURE_OPENAI_API_VERSION" && !options.base_url.is_empty() {
                return options.base_url.trim_end_matches('/').into();
            }
            var(key)
                .unwrap_or_else(|_| fallback.into())
                .trim_end_matches('/')
                .to_string()
        };
        let env = |key: &str| {
            if key == "AZURE_OPENAI_ENDPOINT" && !options.base_url.is_empty() {
                return Ok(options.base_url.clone());
            }
            let key = if key.ends_with("_KEY") && !options.key_env.is_empty() {
                &options.key_env
            } else {
                key
            };
            var(key).with_context(|| format!("Set {key} or use /model to choose another provider"))
        };
        let req = match p {
            "openai" | "responses" => client
                .post(format!(
                    "{}/{suffix}",
                    base("OPENAI_BASE_URL", "https://api.openai.com/v1")
                ))
                .bearer_auth(env("OPENAI_API_KEY")?),
            "azure" => client
                .post(format!(
                    "{}/openai/deployments/{}/{suffix}",
                    env("AZURE_OPENAI_ENDPOINT")?.trim_end_matches('/'),
                    self.name
                ))
                .query(&[(
                    "api-version",
                    base("AZURE_OPENAI_API_VERSION", "2024-10-21"),
                )])
                .header("api-key", env("AZURE_OPENAI_API_KEY")?),
            "ollama" => client.post(format!(
                "{}/v1/{suffix}",
                base("OLLAMA_HOST", "http://localhost:11434")
            )),
            "anthropic" => client
                .post(format!(
                    "{}/v1/messages",
                    base("ANTHROPIC_BASE_URL", "https://api.anthropic.com")
                ))
                .header("x-api-key", env("ANTHROPIC_API_KEY")?)
                .header("anthropic-version", "2023-06-01"),
            "copilot" | "chatgpt" => {
                // Account credentials never follow a configurable API base URL.
                #[cfg(not(test))]
                let host = if p == "copilot" {
                    auth::COPILOT
                } else {
                    auth::CODEX
                };
                #[cfg(test)]
                let host = {
                    assert!(options.base_url.starts_with("http://127.0.0.1:"));
                    &options.base_url
                };
                auth::account(client.post(format!("{host}/{suffix}")), p, &cache)?
            }
            "antigravity" => auth::account(
                client.post(format!(
                    "{}:streamGenerateContent?alt=sse",
                    cache["endpoint"].as_str().unwrap_or(auth::CLOUD)
                )),
                p,
                &cache,
            )?
            .header("X-Machine-Session-Id", &app.session),
            _ => bail!("Unknown provider {p}"),
        };
        let default_effort = info["default_reasoning_level"].as_str().map(String::from);
        // Rig and external MCP servers can return tools in a different order
        // on each request. Stable ordering preserves provider prefix matches.
        r.tools.sort_by(|a, b| a.name.cmp(&b.name));
        let mut body = encode(
            wire,
            &self.name,
            r,
            &cache,
            &app.session,
            app.settings
                .effort
                .get(&app.model)
                .or(default_effort.as_ref()),
            &self.replay.lock().unwrap(),
        )?;
        if wire == Claude {
            mark_cache_breakpoints(&mut body, self.turn.stable_prompt());
        }
        if info["support_verbosity"] == true
            && let Some(level) = info["default_verbosity"].as_str()
        {
            body["text"]["verbosity"] = json!(level)
        }
        if let Some(limit) = options.max_tokens.filter(|_| p != "chatgpt") {
            match wire {
                Google => body["request"]["generationConfig"]["maxOutputTokens"] = json!(limit),
                Responses => body["max_output_tokens"] = json!(limit),
                Chat | Claude => body["max_tokens"] = json!(limit),
            }
        }
        if let Some(temp) = options.temperature.filter(|_| p != "chatgpt") {
            if wire == Google {
                body["request"]["generationConfig"]["temperature"] = json!(temp)
            } else {
                body["temperature"] = json!(temp)
            }
        }
        let mut req = req.header("Accept", "text/event-stream");
        if info["use_responses_lite"] == true {
            req = req.header("x-openai-internal-codex-responses-lite", "true");
            let mut items = vec![];
            if let Some(tools) = body.as_object_mut().unwrap().remove("tools") {
                items.push(json!({"type":"additional_tools","role":"developer","tools":tools}));
            }
            items.push(json!({"role":"developer","content":[{"type":"input_text","text":body["instructions"]}]}));
            items.append(body["input"].as_array_mut().unwrap());
            body["input"] = json!(items);
            body["instructions"] = json!("");
            body["parallel_tool_calls"] = json!(false);
            body["reasoning"]["context"] = json!("all_turns");
        }
        let handshake = std::time::Instant::now();
        let res = self.open_stream(req, body, wire, info, summary).await?;
        self.turn.log(
            "DEBUG",
            &format!(
                "http.connected status={} elapsed_ms={}",
                res.status().as_u16(),
                handshake.elapsed().as_millis()
            ),
        );
        let mut stream = res.bytes_stream().eventsource();
        let mut response = Decoder::default();
        while let Some(event) = stream.next().await {
            let data = event?.data;
            if data.trim() == "[DONE]" {
                response.finished = true;
                break;
            }
            if data.trim().is_empty() {
                continue;
            }
            let v: V = serde_json::from_str(&data)?;
            if response.text.is_empty()
                && ["error", "response.failed"].contains(&v["type"].as_str().unwrap_or_default())
                && compaction::overflow(&data)
            {
                bail!("Provider context length exceeded")
            }
            let delta = response.feed(wire, &v)?;
            let thinking = std::mem::take(&mut response.thinking.visible);
            if !summary && self.turn.progress.is_none() && !thinking.is_empty() {
                self.turn.emit(Event::Thinking(thinking));
            }
            if !summary && !delta.is_empty() {
                if let Some(p) = &self.turn.progress {
                    let mut p = p.lock().unwrap();
                    p.preview.push_str(&delta);
                    if p.preview.len() > 8192 {
                        let cut = p.preview.ceil_char_boundary(p.preview.len() - 8192);
                        p.preview.drain(..cut);
                    }
                } else {
                    self.turn.emit(Event::Text(delta));
                }
            }
        }
        ensure!(response.finished, "Stream interrupted before completion");
        let tail = response.thinking.finish();
        response.text += &tail;
        if !summary && self.turn.progress.is_none() {
            if !response.thinking.visible.is_empty() {
                self.turn.emit(Event::Thinking(std::mem::take(
                    &mut response.thinking.visible,
                )));
            }
            if !tail.is_empty() {
                self.turn.emit(Event::Text(tail));
            }
        }
        self.turn.record_usage(
            summary,
            response.input,
            response.output,
            response.cached,
            response.written,
        );
        self.turn
            .emit(Event::Usage(response.input, response.output));
        if !summary && response.input > 0 {
            let total = response.input.saturating_add(response.output);
            *app.shared.context_tokens.lock().unwrap() = Some(total);
            let usage = app.measure_context(Some(total), 0, 0);
            if self.turn.progress.is_none() && !usage.history_bytes {
                self.turn.emit(Event::Context(usage));
            }
        }
        if response.cached != 0 || response.written != 0 {
            self.turn.emit(Event::CacheUsage {
                read: response.cached,
                written: response.written,
            });
        }
        if let Some(p) = &self.turn.progress {
            p.lock().unwrap().charge(response.input, response.output)?;
        }
        if !summary && let Some(call) = response.calls.values().next() {
            self.replay
                .lock()
                .unwrap()
                .insert(call.key.clone(), std::mem::take(&mut response.replay));
        }
        response.finish()
    }
}

// Attach explicit cache boundaries only to a native Messages request. This
// operates on the final wire copy, after compaction, never on Rig history.
fn mark_cache_breakpoints(body: &mut V, stable: &str) {
    let marker = json!({"type":"ephemeral"});
    if let Some(last) = body
        .get_mut("tools")
        .and_then(V::as_array_mut)
        .and_then(|ts| ts.last_mut())
    {
        last["cache_control"] = marker.clone();
    }
    if let Some(text) = body["system"].as_str().filter(|s| !s.trim().is_empty()) {
        let (base, context) = text
            .strip_prefix(stable)
            .map_or((text, ""), |rest| (stable, rest));
        let mut blocks = vec![json!({"type":"text","text":base,"cache_control":marker})];
        if !context.trim().is_empty() {
            blocks.push(json!({"type":"text","text":context}));
        }
        body["system"] = json!(blocks);
    }
    if let Some(block) = body["messages"]
        .as_array_mut()
        .and_then(|ms| ms.last_mut())
        .and_then(|m| m["content"].as_array_mut())
        .and_then(|blocks| blocks.last_mut())
        && matches!(
            block["type"].as_str(),
            Some("text" | "tool_result" | "image" | "tool_use")
        )
    {
        block["cache_control"] = marker;
    }
}

fn encode(
    w: Wire,
    name: &str,
    r: CompletionRequest,
    cache: &V,
    session: &str,
    effort: Option<&String>,
    replay: &BTreeMap<String, Replay>,
) -> Result<V> {
    let mut system = r.preamble.unwrap_or_default();
    let mut messages = vec![];
    let mut names = BTreeMap::new();
    for m in r.chat_history.iter() {
        let mut blocks = vec![];
        let mut calls = vec![];
        let mut text = String::new();
        let role = match m {
            Message::System { content } => {
                if !system.contains(content) {
                    system += content
                }
                continue;
            }
            Message::User { content } => {
                for part in content.iter() {
                    match part {
                        UserContent::Text(t) => blocks.push(match w {
                            Google => json!({"text":t.text}),
                            Responses => json!({"type":"input_text","text":t.text}),
                            _ => json!({"type":"text","text":t.text}),
                        }),
                        UserContent::Image(i) => {
                            if let DocumentSourceKind::Base64(data) = &i.data {
                                let uri = format!("data:image/png;base64,{data}");
                                blocks.push(match w {
                                    Google => json!({"inlineData":{"mimeType":"image/png","data":data}}),
                                    Claude => json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}),
                                    Chat => json!({"type":"image_url","image_url":{"url":uri}}),
                                    Responses => json!({"type":"input_image","image_url":uri}),
                                })
                            }
                        }
                        UserContent::ToolResult(t) => {
                            let result = t
                                .content
                                .iter()
                                .filter_map(|x| {
                                    if let ToolResultContent::Text(t) = x {
                                        Some(t.text.as_str())
                                    } else {
                                        None
                                    }
                                })
                                .collect::<String>();
                            match w {
                                Chat => messages.push(json!({"role":"tool","tool_call_id":t.id,"content":result})),
                                Responses => messages.push(json!({"type":"function_call_output","call_id":t.id,"output":result})),
                                Google => blocks.push(json!({"functionResponse":{"name":names.get(&t.id),"response":{"output":result}}})),
                                Claude => blocks.push(json!({"type":"tool_result","tool_use_id":t.id,"content":result})),
                            }
                        }
                        _ => {}
                    }
                }
                "user"
            }
            Message::Assistant { content, .. } => {
                let round = content.iter().find_map(|part| match part {
                    AssistantContent::ToolCall(call) => replay.get(&call.id),
                    _ => None,
                });
                if let Some(state) = round {
                    match w {
                        Responses => messages.extend_from_slice(&state.blocks),
                        Claude | Google => blocks.extend_from_slice(&state.blocks),
                        Chat => {}
                    }
                }
                for part in content.iter() {
                    match part {
                        AssistantContent::Text(t) => match w {
                            Chat => text += &t.text,
                            Responses => {
                                messages.push(json!({"role":"assistant","content":t.text}))
                            }
                            Claude => blocks.push(json!({"type":"text","text":t.text})),
                            Google => blocks.push(json!({"text":t.text})),
                        },
                        AssistantContent::ToolCall(t) => {
                            let f = &t.function;
                            names.insert(t.id.clone(), f.name.clone());
                            match w {
                                Chat => calls.push(json!({"type":"function","id":t.id,"function":{"name":f.name,"arguments":f.arguments.to_string()}})),
                                Responses => messages.push(json!({"type":"function_call","call_id":t.id,"name":f.name,"arguments":f.arguments.to_string()})),
                                Claude => blocks.push(json!({"type":"tool_use","id":t.id,"name":f.name,"input":f.arguments})),
                                Google => {
                                    let mut item = json!({"functionCall":{"name":f.name,"args":f.arguments}});
                                    if let Some(sig) = &t.signature {
                                        item["thoughtSignature"] = json!(sig)
                                    }
                                    blocks.push(item)
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if w == Chat {
                    let mut item = json!({"role":"assistant","content":text});
                    if !calls.is_empty() {
                        item["tool_calls"] = json!(calls)
                    }
                    if let Some(state) = round {
                        for (key, value) in &state.fields {
                            item[key] = json!(value);
                        }
                    }
                    messages.push(item);
                }
                if w == Google { "model" } else { "assistant" }
            }
        };
        if !blocks.is_empty() {
            messages.push(if w == Google {
                json!({"role":role,"parts":blocks})
            } else if w == Chat && blocks.len() == 1 && blocks[0]["type"] == "text" {
                json!({"role":role,"content":blocks[0]["text"]})
            } else {
                json!({"role":role,"content":blocks})
            })
        }
    }
    let tools: Vec<_> = r
        .tools
        .iter()
        .map(|t| {
            let f = json!({"name":t.name,"description":t.description,"parameters":t.parameters});
            match w {
                Claude => json!({"name":t.name,"description":t.description,"input_schema":t.parameters}),
                Google => f,
                Chat => json!({"type":"function","function":f}),
                Responses => json!({"type":"function","name":t.name,"description":t.description,"parameters":t.parameters}),
            }
        })
        .collect();
    let mut b = match w {
        Chat => {
            messages.insert(0, json!({"role":"system","content":system}));
            json!({"model":name,"messages":messages,"stream":true,"stream_options":{"include_usage":true}})
        }
        Responses => {
            json!({"model":name,"instructions":system,"input":messages,"stream":true,"store":false,"include":["reasoning.encrypted_content"]})
        }
        Claude => {
            json!({"model":name,"system":system,"messages":messages,"stream":true,"max_tokens":16384})
        }
        Google => {
            json!({"model":name,"project":cache["project"],"userAgent":"antigravity","requestType":"agent","requestId":format!("agent-{}",uuid::Uuid::new_v4()),"request":{"sessionId":session,"systemInstruction":{"role":"user","parts":[{"text":system}]},"contents":messages}})
        }
    };
    if !tools.is_empty() {
        if w == Google {
            b["request"]["tools"] = json!([{"functionDeclarations":tools}]);
            let mode = if name.starts_with("claude") {
                "VALIDATED"
            } else {
                "AUTO"
            };
            b["request"]["toolConfig"]["functionCallingConfig"] = json!({"mode":mode});
        } else {
            b["tools"] = json!(tools)
        }
    }
    if let Some(e) = effort {
        let budget = match e.as_str() {
            "low" => 2048,
            "medium" => 8192,
            "xhigh" => 24576,
            "max" => 32768,
            _ => 16384,
        };
        match w {
            Google => {
                b["request"]["generationConfig"]["thinkingConfig"] =
                    json!({"thinkingBudget":budget})
            }
            Chat => b["reasoning_effort"] = json!(e),
            Responses => b["reasoning"] = json!({"effort":e}),
            Claude => b["output_config"]["effort"] = json!(e),
        }
    }
    Ok(b)
}

#[derive(Default)]
struct Call {
    key: String,
    name: String,
    args: String,
    sig: Option<String>,
}
const CHAT_REASONING: [&str; 3] = ["reasoning_text", "reasoning_opaque", "reasoning_content"];

#[derive(Default)]
struct Replay {
    fields: BTreeMap<String, String>,
    blocks: Vec<V>,
}
#[derive(Default)]
struct Decoder {
    thinking: thinking::Thinking,
    replay: Replay,
    text: String,
    calls: BTreeMap<u64, Call>,
    input: u64,
    uncached: u64,
    cached: u64,
    written: u64,
    output: u64,
    finished: bool,
}
impl Decoder {
    fn feed(&mut self, w: Wire, v: &V) -> Result<String> {
        let kind = v["type"].as_str().unwrap_or("");
        ensure!(
            v["error"].is_null()
                && !matches!(kind, "error" | "response.failed" | "response.incomplete"),
            "Provider reported {} {}",
            kind,
            v["error"]["code"].as_str().unwrap_or("stream error")
        );
        let mut delta = String::new();
        let index = v["index"].as_u64().unwrap_or(0);
        let usage = match w {
            Chat => {
                let chunk = v
                    .get("chunk")
                    .filter(|c| c["choices"].is_array())
                    .unwrap_or(v);
                let choice = &chunk["choices"][0];
                let d = choice.get("delta").unwrap_or(&choice["message"]);
                for field in CHAT_REASONING {
                    if let Some(part) = d[field].as_str() {
                        self.replay
                            .fields
                            .entry(field.into())
                            .or_default()
                            .push_str(part);
                    }
                }
                delta = self.thinking.chat(d);
                if let Some(arr) = d["tool_calls"].as_array() {
                    for t in arr {
                        let c = self
                            .calls
                            .entry(t["index"].as_u64().unwrap_or(0))
                            .or_default();
                        if let Some(key) = t["id"].as_str() {
                            c.key = key.into()
                        }
                        c.name += t["function"]["name"].as_str().unwrap_or("");
                        c.args += t["function"]["arguments"].as_str().unwrap_or("");
                    }
                }
                if let Some(reason) = choice["finish_reason"].as_str() {
                    ensure!(
                        matches!(reason, "stop" | "tool_calls"),
                        "Incomplete response ({reason})"
                    );
                    self.finished = true
                }
                &chunk["usage"]
            }
            Responses => {
                self.thinking.responses(v);
                if kind == "response.output_text.delta" {
                    delta += v["delta"].as_str().unwrap_or("")
                }
                if kind == "response.output_item.done"
                    && v["item"]["type"] == "reasoning"
                    && v["item"]["encrypted_content"].is_string()
                {
                    self.replay.blocks.push(v["item"].clone());
                }
                if kind == "response.output_item.done" && v["item"]["type"] == "function_call" {
                    let t = &v["item"];
                    self.calls.insert(
                        v["output_index"].as_u64().unwrap_or(0),
                        Call {
                            key: t["call_id"].as_str().unwrap_or("").into(),
                            name: t["name"].as_str().unwrap_or("").into(),
                            args: t["arguments"].as_str().unwrap_or("").into(),
                            sig: None,
                        },
                    );
                }
                if kind == "response.completed" {
                    self.finished = true
                }
                &v["response"]["usage"]
            }
            Claude => {
                match kind {
                    "content_block_start"
                        if matches!(
                            v["content_block"]["type"].as_str(),
                            Some("thinking" | "redacted_thinking")
                        ) =>
                    {
                        if v["content_block"]["type"] == "thinking" {
                            self.thinking.visible +=
                                v["content_block"]["thinking"].as_str().unwrap_or("");
                        }
                        self.replay.blocks.push(v["content_block"].clone());
                    }
                    "content_block_start" if v["content_block"]["type"] == "tool_use" => {
                        let t = &v["content_block"];
                        self.calls.insert(
                            index,
                            Call {
                                key: t["id"].as_str().unwrap_or("").into(),
                                name: t["name"].as_str().unwrap_or("").into(),
                                ..Default::default()
                            },
                        );
                    }
                    "content_block_delta" => {
                        let d = &v["delta"];
                        if let Some(block) = self.replay.blocks.last_mut()
                            && block["type"] == "thinking"
                        {
                            self.thinking.visible += d["thinking"].as_str().unwrap_or("");
                            for k in ["thinking", "signature"] {
                                if let Some(chunk) = d[k].as_str() {
                                    if !block[k].is_string() {
                                        block[k] = V::String(String::new());
                                    }
                                    if let V::String(value) = &mut block[k] {
                                        value.push_str(chunk);
                                    }
                                }
                            }
                        }
                        delta += d["text"].as_str().unwrap_or("");
                        if let Some(args) = d["partial_json"].as_str() {
                            self.calls.entry(index).or_default().args += args
                        }
                    }
                    "message_stop" => self.finished = true,
                    "message_delta" => ensure!(
                        v["delta"]["stop_reason"] != "max_tokens",
                        "Output truncated"
                    ),
                    _ => {}
                }
                if kind == "message_start" {
                    &v["message"]["usage"]
                } else {
                    &v["usage"]
                }
            }
            Google => {
                let r = v.get("response").unwrap_or(v);
                let c = &r["candidates"][0];
                if let Some(parts) = c["content"]["parts"].as_array() {
                    for part in parts {
                        if part["thought"] == true {
                            self.thinking.visible += part["text"].as_str().unwrap_or("");
                            self.replay.blocks.push(part.clone());
                            continue;
                        }
                        delta += part["text"].as_str().unwrap_or("");
                        let f = &part["functionCall"];
                        if let Some(name) = f["name"].as_str() {
                            self.calls.insert(
                                self.calls.len() as u64,
                                Call {
                                    key: id(),
                                    name: name.into(),
                                    args: f["args"].to_string(),
                                    sig: part["thoughtSignature"].as_str().map(String::from),
                                },
                            );
                        }
                    }
                }
                if let Some(reason) = c["finishReason"].as_str() {
                    ensure!(reason == "STOP", "Incomplete response ({reason})");
                    self.finished = true
                }
                &r["usageMetadata"]
            }
        };
        self.cached = usage["cache_read_input_tokens"]
            .as_u64()
            .or_else(|| usage["input_tokens_details"]["cached_tokens"].as_u64())
            .or_else(|| usage["prompt_tokens_details"]["cached_tokens"].as_u64())
            .or_else(|| usage["cachedContentTokenCount"].as_u64())
            .unwrap_or(self.cached);
        if w == Claude {
            // Messages splits input across three counters, and a later delta
            // may contain only the output count.
            self.uncached = usage["input_tokens"].as_u64().unwrap_or(self.uncached);
            self.written = usage["cache_creation_input_tokens"]
                .as_u64()
                .unwrap_or(self.written);
            self.input = self
                .uncached
                .saturating_add(self.cached)
                .saturating_add(self.written);
        } else {
            self.input = usage["prompt_tokens"]
                .as_u64()
                .or_else(|| usage["input_tokens"].as_u64())
                .or_else(|| usage["promptTokenCount"].as_u64())
                .unwrap_or(self.input);
        }
        for k in ["completion_tokens", "output_tokens", "candidatesTokenCount"] {
            if let Some(n) = usage[k].as_u64() {
                self.output = n
            }
        }
        self.text += &delta;
        Ok(delta)
    }
    fn finish(self) -> Result<CompletionResponse<()>> {
        let mut parts = vec![];
        if !self.text.is_empty() {
            parts.push(AssistantContent::text(self.text))
        }
        for c in self.calls.into_values() {
            ensure!(!c.name.is_empty(), "Missing tool name");
            let args = if c.args.is_empty() {
                json!({})
            } else {
                serde_json::from_str(&c.args)?
            };
            let mut part = AssistantContent::tool_call(
                if c.key.is_empty() { id() } else { c.key },
                c.name,
                args,
            );
            if let AssistantContent::ToolCall(t) = &mut part {
                t.signature = c.sig
            }
            parts.push(part);
        }
        Ok(CompletionResponse {
            choice: OneOrMany::many(parts).context("Empty model response")?,
            message_id: None,
            usage: Usage {
                input_tokens: self.input,
                output_tokens: self.output,
                total_tokens: self.input + self.output,
                cached_input_tokens: self.cached,
            },
            raw_response: (),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_cache_accounting_does_not_double_count_hits() {
        for (wire, frame) in [
            (
                Chat,
                json!({"usage":{"prompt_tokens":120,"prompt_tokens_details":{"cached_tokens":100}}}),
            ),
            (
                Responses,
                json!({"type":"response.completed","response":{"usage":{"input_tokens":120,"input_tokens_details":{"cached_tokens":100}}}}),
            ),
            (
                Google,
                json!({"usageMetadata":{"promptTokenCount":120,"cachedContentTokenCount":100}}),
            ),
            (
                Claude,
                json!({"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":15}}}),
            ),
        ] {
            let mut d = Decoder::default();
            d.feed(wire, &frame).unwrap();
            if wire == Claude {
                d.feed(
                    Claude,
                    &json!({"type":"message_delta","usage":{"output_tokens":20}}),
                )
                .unwrap();
                assert_eq!(d.written, 15);
            }
            d.text = "OK".into();
            let usage = d.finish().unwrap().usage;
            assert_eq!(usage.input_tokens, 120);
            assert_eq!(usage.cached_input_tokens, 100);
        }
    }
    #[test]
    fn native_cache_marks_only_stable_system_final_tool_and_newest_block() {
        let mut request = json!({"system":"base\nscoped","tools":[{"name":"first"},{"name":"last"}],"messages":[{"content":[{"type":"text","text":"old"}]},{"content":[{"type":"tool_result","content":"ok"}]}]});
        mark_cache_breakpoints(&mut request, "base");
        assert_eq!(request["system"][0]["text"], "base");
        assert_eq!(request["system"][1]["text"], "\nscoped");
        assert_eq!(request.to_string().matches("cache_control").count(), 3);
        for path in ["/tools/1", "/messages/1/content/0", "/system/0"] {
            assert_eq!(
                request.pointer(path).unwrap()["cache_control"]["type"],
                "ephemeral"
            );
        }
    }
    #[test]
    fn fragmented_chat_arguments() {
        let mut d = Decoder::default();
        for args in [r#"{"path":"#, r#""."}"#] {
            d.feed(Chat,&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":args}}]}}]})).unwrap();
        }
        assert_eq!(d.calls[&0].args, r#"{"path":"."}"#);
        assert!(d.finish().is_err(), "missing tool name");
    }
    #[test]
    fn decodes_native_calls() {
        for (wire, frames) in [
            (
                Responses,
                vec![
                    json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"call-1","name":"todo_read","arguments":"{}"}}),
                    json!({"type":"response.completed"}),
                ],
            ),
            (
                Claude,
                vec![
                    json!({"type":"content_block_start","content_block":{"type":"tool_use","id":"id-1","name":"todo_read"}}),
                    json!({"type":"content_block_delta","delta":{"partial_json":"{}"}}),
                    json!({"type":"message_stop"}),
                ],
            ),
            (
                Google,
                vec![
                    json!({"response":{"candidates":[{"content":{"parts":[{"functionCall":{"name":"todo_read","args":{}},"thoughtSignature":"sig"}]},"finishReason":"STOP"}]}}),
                ],
            ),
        ] {
            let mut decoder = Decoder::default();
            for frame in frames {
                decoder.feed(wire, &frame).unwrap();
            }
            assert!(decoder.finished);
            let result = decoder.finish().unwrap();
            let AssistantContent::ToolCall(call) = result.choice.first() else {
                panic!("missing tool")
            };
            assert_eq!(call.function.name, "todo_read");
            assert_eq!(call.function.arguments, json!({}));
            if wire == Google {
                assert_eq!(call.signature.as_deref(), Some("sig"))
            }
        }
    }
    #[test]
    fn signed_blocks_stay_off_the_text_channel() {
        let mut d = Decoder::default();
        for frame in [
            json!({"type":"content_block_start","content_block":{"type":"thinking","thinking":""}}),
            json!({"type":"content_block_delta","delta":{"thinking":"fixture"}}),
            json!({"type":"content_block_delta","delta":{"signature":"marker"}}),
        ] {
            assert_eq!(d.feed(Claude, &frame).unwrap(), "");
        }
        assert_eq!(d.replay.blocks[0]["signature"], "marker");
        assert!(d.text.is_empty());
    }
    #[test]
    fn incomplete_streams_fail() {
        let mut d = Decoder::default();
        assert!(
            d.feed(Responses, &json!({"type":"response.incomplete"}))
                .is_err()
        );
        assert!(
            d.feed(Chat, &json!({"choices":[{"finish_reason":"length"}]}))
                .is_err()
        );
    }
}

#[cfg(test)]
mod claude_tests;
#[cfg(test)]
mod followup_tests;
