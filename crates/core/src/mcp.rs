//! MCP clients are created only from the user's private configuration.
use super::*;
use rig::tool::ToolDyn;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

pub(super) enum Server {
    Pipe(Box<Child>, Lines<BufReader<ChildStdout>>),
    Http(reqwest::Client, String, Option<String>),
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
                    use eventsource_stream::Eventsource;
                    use futures::StreamExt;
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
            Self::Http(reqwest::Client::new(), url.into(), None)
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
        let list = server.rpc("tools/list", json!({})).await?;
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
