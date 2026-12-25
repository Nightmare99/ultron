//! MCP clients are created only from the user's private configuration.
use super::*;
use eventsource_stream::{Event as SseEvent, Eventsource};
use futures::{StreamExt, stream::BoxStream};

fn endpoint(base: &reqwest::Url, location: &str) -> Result<reqwest::Url> {
    let endpoint = base.join(location)?;
    ensure!(
        base.origin() == endpoint.origin()
            && endpoint.username().is_empty()
            && endpoint.password().is_none(),
        "MCP endpoint must be same-origin"
    );
    Ok(endpoint)
}

use rig::tool::ToolDyn;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

pub(super) enum Server {
    Pipe(Box<Child>, Lines<BufReader<ChildStdout>>),
    Http(reqwest::Client, String, Option<String>),
    Sse(
        reqwest::Client,
        reqwest::Url,
        BoxStream<'static, Result<SseEvent>>,
    ),
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Self::Pipe(child, _) = self {
            jobs::terminate_group(child.id());
        }
    }
}
impl Server {
    async fn rpc(&mut self, method: &str, params: V) -> Result<V> {
        let mut body = json!({"jsonrpc":"2.0","method":method,"params":params});
        let notify = method.starts_with("notifications/");
        let key = id();
        if !notify {
            body["id"] = json!(key)
        }
        let reply = match self {
            Self::Pipe(child, lines) => {
                let stdin = child.stdin.as_mut().context("MCP closed")?;
                stdin.write_all(format!("{body}\n").as_bytes()).await?;
                stdin.flush().await?;
                if notify {
                    return Ok(V::Null);
                }
                loop {
                    let line = lines.next_line().await?.context("MCP disconnected")?;
                    let reply: V = serde_json::from_str(&line)?;
                    if reply["id"] == key {
                        break reply;
                    }
                }
            }
            Self::Sse(client, url, events) => {
                let res = client.post(url.clone()).json(&body).send().await?;
                ensure!(
                    res.status().is_success(),
                    "MCP request failed ({})",
                    res.status()
                );
                if notify {
                    return Ok(V::Null);
                }
                loop {
                    let event = events.next().await.context("MCP stream ended")??;
                    if event.event != "message" {
                        continue;
                    }
                    let reply: V = serde_json::from_str(&event.data)?;
                    if reply["id"] == key {
                        break reply;
                    }
                }
            }
            Self::Http(client, url, session) => {
                let mut r = client
                    .post(url.as_str())
                    .json(&body)
                    .header("Accept", "application/json, text/event-stream");
                if let Some(s) = session {
                    r = r.header("Mcp-Session-Id", s.as_str());
                }
                let res = r.send().await?.error_for_status()?;
                if let Some(s) = res.headers().get("mcp-session-id") {
                    *session = Some(s.to_str()?.into())
                }
                if notify {
                    return Ok(V::Null);
                }
                if res
                    .headers()
                    .get("content-type")
                    .is_some_and(|s| s.as_bytes().starts_with(b"text/event-stream"))
                {
                    let mut events = res.bytes_stream().eventsource();
                    loop {
                        let event = events.next().await.context("MCP stream ended")??;
                        let r: V = serde_json::from_str(&event.data)?;
                        if r["id"] == key {
                            break r;
                        }
                    }
                } else {
                    res.json().await?
                }
            }
        };
        ensure!(reply["error"].is_null(), "MCP error {}", reply["error"]);
        Ok(reply["result"].clone())
    }
    async fn open(cfg: &V, root: &Path) -> Result<(Self, V)> {
        let mut server = if let Some(url) = cfg["url"].as_str() {
            let mut headers = reqwest::header::HeaderMap::new();
            if let Some(map) = cfg["headers"].as_object() {
                for (k, v) in map {
                    headers.insert(
                        reqwest::header::HeaderName::from_bytes(k.as_bytes())?,
                        reqwest::header::HeaderValue::from_str(
                            v.as_str().context("Expected text header")?,
                        )?,
                    );
                }
            }
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .default_headers(headers)
                .build()?;
            if cfg["transport"] == "sse" {
                let base = reqwest::Url::parse(url)?;
                let res = client
                    .get(base.clone())
                    .header("Accept", "text/event-stream")
                    .send()
                    .await?
                    .error_for_status()?;
                let mut events = res
                    .bytes_stream()
                    .eventsource()
                    .map(|r| r.map_err(anyhow::Error::from))
                    .boxed();
                let url = loop {
                    let event = events.next().await.context("Missing MCP endpoint")??;
                    if event.event == "endpoint" {
                        break endpoint(&base, &event.data)?;
                    }
                };
                Self::Sse(client, url, events)
            } else {
                Self::Http(client, url.into(), None)
            }
        } else {
            let mut cmd = Command::new(cfg["command"].as_str().context("MCP command missing")?);
            if let Some(args) = cfg["args"].as_array() {
                cmd.args(args.iter().filter_map(V::as_str));
            }
            if let Some(env) = cfg["env"].as_object() {
                for (k, v) in env {
                    if let Some(s) = v.as_str() {
                        cmd.env(k, s);
                    }
                }
            }
            #[cfg(unix)]
            cmd.process_group(0);
            let mut child = cmd
                .current_dir(root)
                .kill_on_drop(true)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let lines = BufReader::new(child.stdout.take().unwrap()).lines();
            Self::Pipe(Box::new(child), lines)
        };
        server.rpc("initialize", json!({"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"ultron","version":env!("CARGO_PKG_VERSION")}})).await?;
        server.rpc("notifications/initialized", json!({})).await?;
        let mut list = server.rpc("tools/list", json!({})).await?;
        for _ in 0..100 {
            let Some(cursor) = list["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                break;
            };
            let page = server.rpc("tools/list", json!({"cursor":cursor})).await?;
            list["tools"]
                .as_array_mut()
                .context("Invalid MCP tool list")?
                .extend(
                    page["tools"]
                        .as_array()
                        .context("Invalid MCP page")?
                        .iter()
                        .cloned(),
                );
            list["nextCursor"] = page["nextCursor"].clone();
        }
        Ok((server, list))
    }
}
#[derive(Clone)]
pub(super) struct Remote(Arc<tokio::sync::Mutex<Server>>, String);
impl Remote {
    pub async fn invoke(&self, args: V) -> Result<String> {
        let result = tokio::time::timeout(Duration::from_secs(120), async {
            self.0
                .lock()
                .await
                .rpc("tools/call", json!({"name":self.1,"arguments":args}))
                .await
        })
        .await??;
        Ok(result.to_string())
    }
}
pub async fn connect(turn: &Turn) -> Vec<Box<dyn ToolDyn>> {
    let mut tools: Vec<Box<dyn ToolDyn>> = vec![];
    for (name, cfg) in &turn.app.settings.mcp {
        if cfg["enabled"] == false {
            continue;
        }
        let Ok(Ok((server, list))) = tokio::time::timeout(
            Duration::from_secs(15),
            Server::open(cfg, &turn.app.store.root),
        )
        .await
        else {
            turn.emit(Event::Notice(format!(
                "Could not connect to MCP server {name}"
            )));
            continue;
        };
        let server = Arc::new(tokio::sync::Mutex::new(server));
        for t in list["tools"].as_array().into_iter().flatten() {
            let Some(tool) = t["name"].as_str() else {
                continue;
            };
            let key = format!("mcp_{name}_{tool}");
            if turn.app.settings.disabled_tools.contains(&key) {
                continue;
            }
            tools.push(Box::new(tools::Tool {
                turn: turn.clone(),
                remote: Some(Remote(server.clone(), tool.into())),
                def: rig::completion::ToolDefinition {
                    name: key,
                    description: t["description"].as_str().unwrap_or(tool).into(),
                    parameters: t["inputSchema"].clone(),
                },
            }))
        }
    }
    tools
}

impl Backend {
    pub async fn mcp_status(&self) -> String {
        futures::future::join_all(self.settings.mcp.iter().map(|(name, cfg)| async move {
            if cfg["enabled"] == false {
                return format!("{name} · disabled");
            }
            match tokio::time::timeout(Duration::from_secs(15), Server::open(cfg, &self.store.root))
                .await
            {
                Ok(Ok((_, list))) => {
                    let names = list["tools"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|t| t["name"].as_str())
                        .collect::<Vec<_>>();
                    format!(
                        "{name} · connected · {} tools\n{}",
                        names.len(),
                        names.join(", ")
                    )
                }
                Ok(Err(_)) => format!("{name} · connection failed"),
                Err(_) => format!("{name} · timed out"),
            }
        }))
        .await
        .join("\n")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sse_endpoint_is_bound_to_origin() {
        let base = reqwest::Url::parse("https://example.org/sse").unwrap();
        assert_eq!(
            endpoint(&base, "/messages?id=123").unwrap().path(),
            "/messages"
        );
        assert!(endpoint(&base, "//other.local/messages").is_err());
        assert!(endpoint(&base, "http://example.org/messages").is_err());
    }
}
