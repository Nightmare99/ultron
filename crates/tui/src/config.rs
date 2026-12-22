use super::*;
use axum::{Json, Router, http::header, response::Html, routing::get};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use ultron_core::Settings;

#[derive(Default)]
struct Login {
    message: String,
    task: Option<tokio::task::AbortHandle>,
}
type Progress = Arc<Mutex<Login>>;

async fn account_action(store: Store, state: Progress, action: Value) -> Result<String> {
    let p = action["provider"]
        .as_str()
        .context("Select an account")?
        .to_string();
    anyhow::ensure!(
        matches!(p.as_str(), "chatgpt" | "antigravity" | "copilot"),
        "Unsupported provider"
    );
    let mut login = state.lock().unwrap();
    if let Some(old) = login.task.take() {
        old.abort()
    }
    if action["disconnect"] == true {
        store.logout(&p)?;
        login.message = format!("Disconnected {p}");
        return Ok(login.message.clone());
    }
    if action["cancel"] == true {
        login.message = "Login cancelled".into();
        return Ok(login.message.clone());
    }
    let accepted = action["accepted"] == true && p == "antigravity";
    login.message = format!("Connecting {p}…");
    let progress = state.clone();
    let backend = Backend::open(store)?;
    let handle = tokio::spawn(async move {
        if action["refresh"] == true {
            let result = backend.refresh_models(&p).await;
            progress.lock().unwrap().message = match result {
                Ok(m) => format!("Refreshed {} {p} models", m.len()),
                Err(e) => format!("{e:#}"),
            };
            return;
        }
        let (tx, mut rx) = channel();
        let future = backend.login(&p, tx);
        tokio::pin!(future);
        loop {
            tokio::select! {
            result=&mut future=>{
            progress.lock().unwrap().message=result.unwrap_or_else(|e|format!("{e:#}"));break
            }
            Some(event)=rx.recv()=>match event{
            Event::Notice(text)=>progress.lock().unwrap().message=text,
            Event::Question{reply,..}=>{let _=reply.send(if accepted{"yes"}else{"no"}.into());}
            _=>{}
            }
            }
        }
    });
    login.task = Some(handle.abort_handle());
    Ok(login.message.clone())
}
fn routes(store: Store, path: &str) -> Router {
    let s = store.clone();
    let store_for_accounts = s.clone();
    let store_for_login = s.clone();
    let api = get(move || async move { store.settings().map(Json).map_err(|e| e.to_string()) })
        .post(move |Json(cfg): Json<Settings>| async move {
            if cfg.max_turns == 0 || cfg.compact_bytes == 0 || cfg.model.trim().is_empty() {
                return Err("Set a model, positive turns and positive context limit".to_string());
            }
            s.configure(&cfg)
                .map(|_| "Saved · restart Ultron to apply")
                .map_err(|e| e.to_string())
        });
    // Each launch uses a fresh local capability. Never send account tokens to JS.
    let state: Progress = Default::default();
    let current = state.clone();
    let page = get(|| async {
        let headers = [
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::CACHE_CONTROL, "no-store"),
        ];
        (headers, Html(include_str!("config.html")))
    });
    let accounts = get(move || async move {
        let available = ["chatgpt", "copilot", "antigravity"].map(|p| {
            let connected = store_for_accounts.home.join(format!("{p}.json")).is_file();
            json!({"provider":p,"connected":connected})
        });
        let login = current.lock().unwrap();
        let busy = login.task.as_ref().is_some_and(|t| !t.is_finished());
        Json(json!({
            "accounts":available,
            "models":store_for_accounts.models(),
            "message":login.message,"busy":busy
        }))
    })
    .post(move |Json(request): Json<Value>| async move {
        account_action(store_for_login, state, request)
            .await
            .unwrap_or_else(|e| e.to_string())
    });
    Router::new()
        .route(&format!("{path}/"), page)
        .route(&format!("{path}/settings"), api)
        .route(&format!("{path}/accounts"), accounts)
}
pub async fn serve(store: Store, port: u16, no_browser: bool) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let address = listener.local_addr()?;
    let path = format!("/{}", uuid::Uuid::new_v4());
    let url = format!("http://{address}{path}/");
    println!("Open {url}\nPress Ctrl+C to stop");
    if !no_browser && std::env::var_os("ULTRON_NO_BROWSER").is_none() {
        let _ = webbrowser::open(&url);
    }
    axum::serve(listener, routes(store, &path)).await?;
    Ok(())
}
