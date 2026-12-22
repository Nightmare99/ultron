use super::*;
use axum::{Json, Router, response::Html, routing::get};
use ultron_core::Settings;
pub async fn serve(store: Store) -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let path = format!("/{}", uuid::Uuid::new_v4());
    let url = format!("http://{address}{path}/");
    let s = store.clone();
    let api = get(move || async move { store.settings().map(Json).map_err(|e| e.to_string()) })
        .post(move |Json(cfg): Json<Settings>| async move {
            s.configure(&cfg)
                .map(|_| "Saved · restart Ultron to apply")
                .map_err(|e| e.to_string())
        });
    let app = Router::new()
        .route(
            &format!("{path}/"),
            get(|| async { Html(include_str!("config.html")) }),
        )
        .route(&format!("{path}/settings"), api);
    println!("Open {url}\nPress Ctrl+C to stop");
    let _ = webbrowser::open(&url);
    axum::serve(listener, app).await?;
    Ok(())
}
