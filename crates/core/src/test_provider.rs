use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

pub(super) async fn setup() -> (tempfile::TempDir, Backend, TcpListener) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().into(), dir.path().join("state")).unwrap();
    let mut app = Backend::open(store).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    app.model = "ollama:test".into();
    app.settings.options.insert(
        app.model.clone(),
        ModelOptions {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            timeout: Some(5),
            ..Default::default()
        },
    );
    (dir, app, listener)
}
pub(super) async fn respond(listener: &TcpListener, delta: V, status: u16) -> V {
    respond_with_headers(listener, delta, status).await.0
}
pub(super) async fn respond_with_headers(
    listener: &TcpListener,
    delta: V,
    status: u16,
) -> (V, String) {
    respond_with_usage(listener, delta, status, V::Null).await
}
pub(super) async fn respond_with_usage(
    listener: &TcpListener,
    delta: V,
    status: u16,
    usage: V,
) -> (V, String) {
    let frame = json!({"usage":usage,"choices":[{"finish_reason":if delta["tool_calls"].is_array(){"tool_calls"}else{"stop"},"delta":delta}]});
    let s = if status >= 400 {
        delta.to_string()
    } else {
        format!("data: {frame}\n\ndata: [DONE]\n\n")
    };
    send(listener, status, s).await
}
pub(super) async fn respond_events(listener: &TcpListener, events: &[V]) -> (V, String) {
    let data = events.iter().map(|v| format!("data: {v}\n\n")).collect();
    send(listener, 200, data).await
}
async fn send(listener: &TcpListener, status: u16, s: String) -> (V, String) {
    let mut headers = String::new();
    let (socket, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut stream = BufReader::new(socket);
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line.to_ascii_lowercase());
        if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap();
        }
    }
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await.unwrap();
    let req = serde_json::from_slice(&buf).unwrap();
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s}",
        s.len()
    );
    stream
        .get_mut()
        .write_all(response.as_bytes())
        .await
        .unwrap();
    (req, headers)
}
pub(super) fn call(id: &str, name: &str, args: V) -> V {
    json!({"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}]})
}
