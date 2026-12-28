pub(super) mod quotas;
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use reqwest::{Client, RequestBuilder, Url};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::{sleep, timeout},
};
const GH: &str = "Iv1.b507a08c87ecfe98";
const OPENAI: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const GOOGLE: &str = "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
pub const CODEX: &str = "https://chatgpt.com/backend-api/codex";
pub const COPILOT: &str = "https://api.githubcopilot.com";
pub const CLOUD: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal";
static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
fn client() -> Client {
    Client::builder()
        .user_agent("ultron/0.1")
        .timeout(Duration::from_secs(45))
        .build()
        .unwrap()
}
async fn send(r: RequestBuilder) -> Result<V> {
    Ok(r.header("accept", "application/json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}
fn field<'a>(v: &'a V, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {k} in login response"))
}
pub fn account(r: RequestBuilder, p: &str, v: &V) -> Result<RequestBuilder> {
    let r = r.bearer_auth(field(v, "access_token")?);
    Ok(match p {
        "copilot" => r
            .header("Copilot-Integration-Id", "vscode-chat")
            .header("Editor-Version", "vscode/1.99.3")
            .header("Editor-Plugin-Version", "copilot-chat/0.26.7")
            .header("Openai-Intent", "conversation-panel")
            .header("X-GitHub-Api-Version", "2025-04-01")
            .header("user-agent", "GitHubCopilotChat/0.26.7"),
        "chatgpt" => r.header("chatgpt-account-id", field(v, "account_id")?),
        "antigravity" => r
            .header("x-client-name", "antigravity")
            .header("x-client-version", "1.110.0")
            .header(
                "user-agent",
                format!(
                    "antigravity/hub/2.25.0 {}/{}",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            ),
        _ => bail!("Unknown account"),
    })
}
async fn exchange(p: &str, mut cache: V, mut form: V) -> Result<V> {
    if p == "copilot" {
        let v = send(
            client()
                .get("https://api.github.com/copilot_internal/v2/token")
                .header(
                    "authorization",
                    format!("token {}", field(&cache, "github_token")?),
                )
                .header("Editor-Version", "vscode/1.99.3"),
        )
        .await?;
        cache["access_token"] = json!(field(&v, "token")?);
        cache["expires_at"] = v["expires_at"].clone();
        return Ok(cache);
    }
    let url = if p == "chatgpt" {
        form["client_id"] = json!(OPENAI);
        "https://auth.openai.com/oauth/token"
    } else {
        form["client_id"] =
            json!(std::env::var("ANTIGRAVITY_CLIENT_ID").unwrap_or_else(|_| GOOGLE.into()));
        form["client_secret"] = json!(google_registration()?);
        "https://oauth2.googleapis.com/token"
    };
    let v = send(client().post(url).form(&form)).await?;
    cache["access_token"] = json!(field(&v, "access_token")?);
    if v["refresh_token"].is_string() {
        cache["refresh_token"] = v["refresh_token"].clone()
    }
    field(&cache, "refresh_token")?;
    cache["expires_at"] = json!(now() + v["expires_in"].as_u64().unwrap_or(3600));
    if p == "chatgpt" {
        // Extract routing metadata from the token response, never use it to authorize.
        for k in ["id_token", "access_token"] {
            if let Some(claims) = v[k]
                .as_str()
                .and_then(|s| s.split('.').nth(1))
                .and_then(|s| B64.decode(s).ok())
                .and_then(|b| serde_json::from_slice::<V>(&b).ok())
                && let Some(key) = claims["https://api.openai.com/auth"]["chatgpt_account_id"]
                    .as_str()
                    .or(claims["chatgpt_account_id"].as_str())
            {
                cache["account_id"] = json!(key);
                break;
            }
        }
        field(&cache, "account_id")?;
    }
    Ok(cache)
}
pub async fn credentials(s: &Store, p: &str) -> Result<V> {
    let _guard = REFRESH.lock().await;
    let path = s.home.join(format!("{p}.json"));
    let cache: V = read(&path)?;
    ensure!(
        cache.is_object(),
        "Connect your account with /{}-login",
        if p == "chatgpt" { "openai" } else { p }
    );
    if cache["expires_at"].as_u64().unwrap_or(0) > now() + 90 {
        return Ok(cache);
    }
    let body = json!({"grant_type":"refresh_token","refresh_token":cache["refresh_token"]});
    let fresh = exchange(p, cache, body).await?;
    write(&path, &fresh)?;
    Ok(fresh)
}
async fn device(tx: &Sender, no_browser: bool) -> Result<V> {
    let v = send(
        client()
            .post("https://github.com/login/device/code")
            .json(&json!({"client_id":GH,"scope":"read:user"})),
    )
    .await?;
    let uri = field(&v, "verification_uri")?;
    tx.send(Event::Notice(format!(
        "Visit {uri} and enter {}",
        field(&v, "user_code")?
    )))
    .ok();
    if !no_browser {
        let _ = webbrowser::open(uri);
    }
    let mut interval = v["interval"].as_u64().unwrap_or(5);
    loop {
        sleep(Duration::from_secs(interval)).await;
        let r = send(client().post("https://github.com/login/oauth/access_token").json(&json!({"client_id":GH,"device_code":v["device_code"],"grant_type":"urn:ietf:params:oauth:grant-type:device_code"}))).await?;
        match r["error"].as_str() {
            Some("authorization_pending") => continue,
            Some("slow_down") => interval += 5,
            Some(e) => bail!("GitHub login failed ({e})"),
            None => {
                return exchange(
                    "copilot",
                    json!({"github_token":field(&r,"access_token")?}),
                    V::Null,
                )
                .await;
            }
        }
    }
}
fn callback(line: &str, path: &str, state: &str) -> Result<String> {
    let url = Url::parse(&format!(
        "http://localhost{}",
        line.split_whitespace().nth(1).context("Missing redirect")?
    ))?;
    let q: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
    ensure!(
        url.path() == path && q.get("state").is_some_and(|v| v == state),
        "Invalid OAuth callback"
    );
    q.get("code").cloned().context("Authorization declined")
}
fn verify_redirect(input: &str, redirect: &str, path: &str, state: &str) -> Result<String> {
    let url = Url::parse(input.trim()).context("Expected the full callback URL")?;
    ensure!(
        url.origin() == Url::parse(redirect)?.origin() && url.path() == path,
        "Unexpected callback origin or path"
    );
    callback(
        &format!(
            "GET {}?{} HTTP/1.1",
            url.path(),
            url.query().unwrap_or_default()
        ),
        path,
        state,
    )
}

fn google_registration() -> Result<String> {
    if let Ok(value) = std::env::var("ANTIGRAVITY_CLIENT_SECRET") {
        return Ok(value);
    }
    if std::env::var_os("ANTIGRAVITY_CLIENT_ID").is_none() {
        let registration = include_str!(concat!(env!("OUT_DIR"), "/google-registration"));
        if !registration.is_empty() {
            return Ok(registration.into());
        }
    }
    bail!("Provide ANTIGRAVITY_CLIENT_SECRET for your installed Google OAuth client")
}

#[derive(Default)]
pub struct LoginOptions {
    pub no_browser: bool,
    pub manual: Option<oneshot::Receiver<String>>,
}
async fn browser(p: &str, tx: &Sender, options: LoginOptions) -> Result<V> {
    let google = p == "antigravity";
    if google {
        google_registration()?;
        let (reply, answer) = oneshot::channel();
        tx.send(Event::Question {
            prompt: "Unofficial Google integration. Clanker reports account bans. Continue?".into(),
            approval: true,
            choices: None,
            reply,
        })
        .ok();
        ensure!(
            matches!(answer.await?.trim(), "y" | "yes"),
            "Login cancelled"
        );
    }
    let ports: Vec<_> = if google {
        (51121..=51126)
            .map(|p| ([127, 0, 0, 1], p).into())
            .collect()
    } else {
        vec![std::net::SocketAddr::from(([127, 0, 0, 1], 1455))]
    };
    let listener = if options.manual.is_some() {
        None
    } else {
        Some(
            TcpListener::bind(&ports[..])
                .await
                .context("Callback port in use. Try --manual --no-browser")?,
        )
    };
    let port = if let Some(l) = &listener {
        l.local_addr()?.port()
    } else {
        ports[0].port()
    };
    let path = if google {
        "/oauth-callback"
    } else {
        "/auth/callback"
    };
    let redirect = format!("http://localhost:{port}{path}");
    let state = uuid::Uuid::new_v4().simple().to_string();
    let verifier = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(if google {
        "https://accounts.google.com/o/oauth2/v2/auth"
    } else {
        "https://auth.openai.com/oauth/authorize"
    })?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("state", &state),
        ("redirect_uri", &redirect),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    if google {
        let client_id = std::env::var("ANTIGRAVITY_CLIENT_ID").unwrap_or_else(|_| GOOGLE.into());
        url.query_pairs_mut().extend_pairs([
            ("client_id", client_id.as_str()),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("scope", "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile https://www.googleapis.com/auth/cclog https://www.googleapis.com/auth/experimentsandconfigs"),
        ]);
    } else {
        url.query_pairs_mut().extend_pairs([
            ("client_id", OPENAI),
            ("scope", "openid profile email offline_access"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
        ]);
    }
    tx.send(Event::Notice(format!(
        "Finish signing in in your browser\n{url}"
    )))
    .ok();
    if !options.no_browser {
        let _ = webbrowser::open(url.as_str());
    }
    if let Some(input) = options.manual {
        let code = verify_redirect(&input.await?, &redirect, path, &state)?;
        return exchange(p,json!({}),json!({"code":code,"redirect_uri":redirect,"code_verifier":verifier,"grant_type":"authorization_code"})).await;
    }
    let listener = listener.context("Missing callback listener")?;
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut line = String::new();
        if !matches!(
            timeout(
                Duration::from_secs(5),
                BufReader::new(&mut stream).read_line(&mut line)
            )
            .await,
            Ok(Ok(_))
        ) {
            continue;
        }
        let Ok(code) = callback(&line, path, &state) else {
            continue;
        };
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/plain\r\n\r\nReturn to Ultron to finish signing in.").await;
        drop(stream);
        return exchange(p, json!({}), json!({"code":code,"redirect_uri":redirect,"code_verifier":verifier,"grant_type":"authorization_code"})).await;
    }
}
async fn cloud(v: &V, action: &str, body: V) -> Result<V> {
    for base in [CLOUD, "https://cloudcode-pa.googleapis.com/v1internal"] {
        let r = account(client().post(format!("{base}:{action}")), "antigravity", v)?.json(&body);
        if let Ok(mut data) = send(r).await {
            data["endpoint"] = json!(base);
            return Ok(data);
        }
    }
    bail!("Antigravity {action} failed. Check account eligibility")
}
// Model eligibility is versioned by the Codex backend. Resolve the release
// metadata only, never download or execute the npm package.
async fn codex_version() -> String {
    static VERSION: tokio::sync::Mutex<Option<(u64, String)>> = tokio::sync::Mutex::const_new(None);
    let mut cached = VERSION.lock().await;
    if let Some((until, version)) = &*cached
        && *until > now()
    {
        return version.clone();
    }
    let result = send(
        client()
            .get("https://registry.npmjs.org/@openai/codex/latest")
            .timeout(Duration::from_secs(4)),
    )
    .await;
    let latest = result
        .ok()
        .and_then(|v| v["version"].as_str().map(String::from))
        .filter(|s| s.split('.').count() == 3 && s.split('.').all(|n| n.parse::<u32>().is_ok()));
    let ttl = if latest.is_some() { 3600 } else { 60 };
    let version = latest.unwrap_or_else(|| "0.179.0".into());
    *cached = Some((now() + ttl, version.clone()));
    version
}

fn catalogue(provider: &str, data: &V) -> Result<V> {
    let chat = provider == "chatgpt";
    let rows = data[if chat { "models" } else { "data" }]
        .as_array()
        .context("Missing model list")?;
    let mut models = json!({});
    for m in rows {
        let Some(name) = m[if chat { "slug" } else { "id" }]
            .as_str()
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if name.to_ascii_lowercase().contains("image") {
            continue;
        }
        if chat {
            if m["supported_in_api"] == false
                || m["visibility"].as_str().is_some_and(|s| s != "list")
            {
                continue;
            }
        } else if m["model_picker_enabled"] == false
            || m["capabilities"]["type"]
                .as_str()
                .is_some_and(|t| t != "chat")
        {
            continue;
        }
        let mut info = json!({});
        for k in [
            "supported_endpoints",
            "use_responses_lite",
            "default_reasoning_level",
            "support_verbosity",
            "default_verbosity",
            "max_input_tokens",
            "context_window",
            "input_token_limit",
            "supported_reasoning_levels",
            "supports_reasoning_summaries",
            "display_name",
        ] {
            if let Some(value) = m.get(k) {
                info[k] = value.clone()
            }
        }
        if provider == "copilot" {
            let limits = &m["capabilities"]["limits"];
            for (key, field) in [
                ("max_context_window_tokens", "context_window"),
                ("max_prompt_tokens", "max_input_tokens"),
            ] {
                if let Some(n) = limits[key].as_u64().filter(|n| *n > 0) {
                    info[field] = json!(n);
                }
            }
        }
        models[name] = info;
    }
    ensure!(
        models.as_object().is_some_and(|m| !m.is_empty()),
        "No supported {provider} models returned"
    );
    Ok(models)
}

pub async fn refresh(s: &Store, p: &str) -> Result<Vec<String>> {
    ensure!(
        matches!(p, "copilot" | "chatgpt" | "antigravity"),
        "Unknown account"
    );
    let mut cache = credentials(s, p).await?;
    let models = discover(p, &mut cache).await?;
    let _guard = REFRESH.lock().await;
    let path = s.home.join(format!("{p}.json"));
    let mut current: V = read(&path)?;
    ensure!(
        current["access_token"] == cache["access_token"],
        "Account changed during refresh. Please retry."
    );
    for k in ["models", "project", "endpoint"] {
        if let Some(v) = cache.get(k) {
            current[k] = v.clone()
        }
    }
    write(&path, &current)?;
    write(&s.home.join(format!("{p}-models.json")), &models)?;
    Ok(models)
}

async fn discover(p: &str, v: &mut V) -> Result<Vec<String>> {
    let mut list = vec![];
    match p {
        "copilot" | "chatgpt" => {
            let url = if p == "copilot" {
                format!("{COPILOT}/models")
            } else {
                format!("{CODEX}/models?client_version={}", codex_version().await)
            };
            let data = send(account(client().get(url), p, v)?).await?;
            let models = catalogue(p, &data)?;
            list.extend(
                models
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(|n| format!("{p}:{n}")),
            );
            v["models"] = models;
        }
        _ => {
            let platform = match std::env::consts::OS {
                "macos" => 1,
                "windows" => 5,
                _ => 3,
            } + u8::from(cfg!(target_arch = "aarch64") && !cfg!(windows));
            let metadata = json!({"ideType":9,"pluginType":2,"platform":platform});
            let mut info = cloud(v, "loadCodeAssist", json!({"metadata":metadata})).await?;
            if info["cloudaicompanionProject"].is_null() {
                let tiers = info["allowedTiers"]
                    .as_array()
                    .context("No eligible tier")?;
                let tier = tiers
                    .iter()
                    .find(|t| t["isDefault"] == true)
                    .or(tiers.first())
                    .context("No eligible tier")?;
                for _ in 0..10 {
                    let r = cloud(
                        v,
                        "onboardUser",
                        json!({"metadata":metadata,"tierId":tier["id"]}),
                    )
                    .await?;
                    if r["done"] == true {
                        info = r["response"].clone();
                        break;
                    }
                    sleep(Duration::from_secs(2)).await;
                }
            }
            let project = &info["cloudaicompanionProject"];
            v["project"] = json!(
                project
                    .as_str()
                    .or(project["id"].as_str())
                    .context("No project")?
            );
            let data = cloud(v, "fetchAvailableModels", json!({"project":v["project"]})).await?;
            v["endpoint"] = data["endpoint"].clone();
            for name in data["models"].as_object().context("No models")?.keys() {
                if (name.starts_with("gemini-") || name.starts_with("claude-"))
                    && !name.contains("image")
                {
                    list.push(format!("{p}:{name}"))
                }
            }
        }
    }
    ensure!(!list.is_empty(), "No available models");
    Ok(list)
}
pub async fn login(s: &Store, p: &str, tx: Sender, options: LoginOptions) -> Result<String> {
    ensure!(
        matches!(p, "copilot" | "chatgpt" | "antigravity"),
        "Unsupported login"
    );
    let mut cache = timeout(Duration::from_secs(600), async {
        if p == "copilot" {
            device(&tx, options.no_browser).await
        } else {
            browser(p, &tx, options).await
        }
    })
    .await
    .context("Login timed out")??;
    let models = discover(p, &mut cache).await?;
    write(&s.home.join(format!("{p}.json")), &cache)?;
    write(&s.home.join(format!("{p}-models.json")), &models)?;
    Ok(format!(
        "Connected {p} · {} models\n/model {}",
        models.len(),
        models[0]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copilot_keeps_nested_context_and_prompt_limits() {
        let data = json!({"data":[{"id":"claude-sonnet", "capabilities":{"type":"chat",
            "limits":{"max_context_window_tokens":200000,"max_prompt_tokens":128000}}}]});
        assert_eq!(
            catalogue("copilot", &data).unwrap(),
            json!({"claude-sonnet":{"context_window":200000,"max_input_tokens":128000}})
        );
    }

    #[test]
    fn chatgpt_uses_slug_and_its_own_visibility_rules() {
        let data = json!({"models":[
            {"slug":"current","id":"opaque","model_picker_enabled":false,"visibility":"list","use_responses_lite":true,"instructions":"skip"},
            {"slug":"older"},{"slug":"hidden","visibility":"hide"},{"slug":"image-1"},{"slug":"unsupported","supported_in_api":false}
        ]});
        assert_eq!(
            catalogue("chatgpt", &data).unwrap(),
            json!({"current":{"use_responses_lite":true},"older":{}})
        );
        assert!(catalogue("chatgpt", &json!({"models":[]})).is_err());
    }
    #[test]
    fn manual_callback_is_bound_to_the_loopback_origin() {
        let redirect = "http://localhost:1455/auth/callback";
        assert_eq!(
            verify_redirect(
                &format!("{redirect}?code=test&state=abc"),
                redirect,
                "/auth/callback",
                "abc"
            )
            .unwrap(),
            "test"
        );
        assert!(
            verify_redirect(
                "https://example.org/auth/callback?code=test&state=abc",
                redirect,
                "/auth/callback",
                "abc"
            )
            .is_err()
        );
    }
    #[test]
    fn oauth_redirect_is_bound_to_login() {
        let url = "GET /auth/callback?code=abc%2Bdef&state=123 HTTP/1.1";
        assert_eq!(callback(url, "/auth/callback", "123").unwrap(), "abc+def");
        assert!(callback(url, "/auth/callback", "456").is_err());
        assert!(callback(url, "/oauth-callback", "123").is_err());
        assert!(
            callback(
                "GET /auth/callback?state=123 HTTP/1.1",
                "/auth/callback",
                "123"
            )
            .is_err()
        );
    }
    #[test]
    fn account_headers_isolate_routing() {
        let v = json!({"access_token":"fixture","account_id":"example"});
        for p in ["copilot", "chatgpt", "antigravity"] {
            let r = account(client().get("http://localhost"), p, &v)
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(r.headers()["authorization"], "Bearer fixture");
            assert_eq!(
                r.headers().contains_key("chatgpt-account-id"),
                p == "chatgpt"
            );
        }
    }
}
