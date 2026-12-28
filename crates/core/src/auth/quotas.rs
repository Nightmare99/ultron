//! On-demand account snapshots. No inference requests, billing estimates,
//! prompt data or provider response bodies enter the frontend.
use super::*;
use ::time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Debug, Default, Serialize)]
pub struct AccountQuota {
    pub plan: Option<String>,
    pub limits: Vec<QuotaLimit>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct QuotaLimit {
    pub label: String,
    /// Percentage available, on a 0–100 scale. Missing is distinct from zero.
    pub remaining_percent: Option<f64>,
    pub remaining: Option<f64>,
    pub total: Option<f64>,
    pub unlimited: bool,
    /// UTC Unix seconds. Absent when there is no known reset.
    pub resets_at: Option<u64>,
}

fn number(v: &V) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| n.is_finite() && *n >= 0.)
}
fn name(v: &V) -> Option<String> {
    let text = v
        .as_str()?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect::<String>();
    (!text.is_empty()).then_some(text)
}
fn timestamp(v: &V) -> Option<u64> {
    if let Some(seconds) = v.as_u64() {
        return (seconds > 0).then_some(seconds);
    }
    let date = v.as_str()?;
    let full;
    let value = if date.len() == 10 {
        full = format!("{date}T00:00:00Z");
        &full
    } else {
        date
    };
    let seconds = OffsetDateTime::parse(value, &Rfc3339)
        .ok()?
        .unix_timestamp();
    (seconds > 0).then_some(seconds as u64)
}
fn chatgpt(data: &V, checked_at: u64) -> AccountQuota {
    let mut account = AccountQuota {
        plan: name(&data["plan_type"]),
        ..Default::default()
    };
    let mut add = |limits: &V, prefix: &str| {
        for (key, fallback) in [
            ("primary_window", "Primary"),
            ("secondary_window", "Secondary"),
        ] {
            let window = &limits[key];
            let Some(used) = number(&window["used_percent"]) else {
                continue;
            };
            let period = match window["limit_window_seconds"].as_u64() {
                Some(604800) => "Weekly".into(),
                Some(86400) => "Daily".into(),
                Some(18000) => "5 hours".into(),
                Some(n) if n > 0 && n % 3600 == 0 => format!("{}h", n / 3600),
                Some(n) if n > 0 => format!("{}m", n.div_ceil(60)),
                _ => fallback.to_owned(),
            };
            account.limits.push(QuotaLimit {
                label: format!("{prefix}{period}"),
                remaining_percent: Some((100. - used).max(0.)),
                resets_at: timestamp(&window["reset_at"])
                    .or_else(|| checked_at.checked_add(window["reset_after_seconds"].as_u64()?)),
                ..Default::default()
            });
        }
    };
    add(&data["rate_limit"], "");
    for extra in data["additional_rate_limits"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(label) = name(&extra["limit_name"]).or_else(|| name(&extra["metered_feature"]))
        {
            add(&extra["rate_limit"], &format!("{label} · "));
        }
    }
    let credits = &data["credits"];
    let unlimited = credits["unlimited"] == true;
    let remaining = number(&credits["balance"]);
    if unlimited || remaining.is_some() {
        account.limits.push(QuotaLimit {
            label: "Credits".into(),
            remaining,
            unlimited,
            ..Default::default()
        });
    }
    account
}

fn copilot(data: &V) -> AccountQuota {
    let mut account = AccountQuota {
        plan: name(&data["copilot_plan"]),
        ..Default::default()
    };
    let snapshots = &data["quota_snapshots"];
    let credits = data["token_based_billing"] == true;
    for (key, label) in [
        ("ai_credits", "AI credits"),
        (
            "premium_interactions",
            if credits {
                "AI credits"
            } else {
                "Premium requests"
            },
        ),
        ("chat", "Chat"),
        ("completions", "Completions"),
    ] {
        let row = &snapshots[key];
        if !row.is_object() || account.limits.iter().any(|limit| limit.label == label) {
            continue;
        }
        let unlimited = row["unlimited"] == true;
        let total = number(&row["entitlement"]).filter(|n| *n > 0.);
        let remaining =
            number(&row["remaining"]).or_else(|| Some((total? - number(&row["used"])?).max(0.)));
        let percent =
            number(&row["percent_remaining"]).or_else(|| Some(remaining? / total? * 100.));
        if !unlimited && remaining.is_none() && percent.is_none() {
            continue;
        }
        account.limits.push(if unlimited {
            QuotaLimit {
                label: label.into(),
                unlimited,
                ..Default::default()
            }
        } else {
            QuotaLimit {
                label: label.into(),
                remaining,
                total,
                remaining_percent: percent.map(|n| n.min(100.)),
                resets_at: timestamp(&row["reset_date"])
                    .or_else(|| timestamp(&data["quota_reset_date_utc"]))
                    .or_else(|| timestamp(&data["quota_reset_date"])),
                ..Default::default()
            }
        });
    }
    account
}

fn antigravity(data: &V) -> AccountQuota {
    let mut account = AccountQuota::default();
    let mut add = |label: String, bucket: &V| {
        let Some(left) = number(&bucket["remainingFraction"]).filter(|n| *n <= 1.) else {
            return;
        };
        account.limits.push(QuotaLimit {
            label,
            remaining_percent: Some(left * 100.),
            // Untouched windows can return a moving now + duration.
            resets_at: if left == 1. {
                None
            } else {
                timestamp(&bucket["resetTime"])
            },
            ..Default::default()
        });
    };
    for group in data["groups"].as_array().into_iter().flatten() {
        let group_name = name(&group["displayName"]).or_else(|| name(&group["name"]));
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            let id = name(&bucket["bucketId"]).unwrap_or_default();
            let family = group_name.as_deref().unwrap_or_else(|| {
                if id.starts_with("gemini-") {
                    "Gemini"
                } else if id.starts_with("3p-") {
                    "Claude and GPT"
                } else {
                    "Models"
                }
            });
            let family = family
                .trim_end_matches(" Models")
                .trim_end_matches(" models");
            let window = name(&bucket["window"])
                .unwrap_or_else(|| id.rsplit('-').next().unwrap_or_default().to_string());
            let label = match window.as_str() {
                "weekly" => "Weekly",
                "5h" => "5 hours",
                "" => "Quota",
                other => other,
            };
            add(format!("{family} · {label}"), bucket);
        }
    }
    // A catalog response is per model. It carries no reliable window length.
    if let Some(models) = data["models"].as_object() {
        for (id, model) in models {
            if !id.contains("image") && (id.starts_with("gemini-") || id.starts_with("claude-")) {
                let label = name(&model["displayName"])
                    .unwrap_or_else(|| id.chars().filter(|c| !c.is_control()).take(80).collect());
                add(label, &model["quotaInfo"]);
            }
        }
    }
    account
}

fn build_request(provider: &str, cache: &V) -> Result<RequestBuilder> {
    match provider {
        "chatgpt" => account(
            client().get("https://chatgpt.com/backend-api/wham/usage"),
            provider,
            cache,
        ),
        // GitHub's user endpoint expects the device login, not the short-lived
        // model token sent to api.githubcopilot.com.
        "copilot" => Ok(client()
            .get("https://api.github.com/copilot_internal/user")
            .header(
                "authorization",
                format!("token {}", field(cache, "github_token")?),
            )
            .header("Editor-Version", "vscode/1.99.3")
            .header("Editor-Plugin-Version", "copilot-chat/0.26.7")),
        _ => bail!("Unsupported account"),
    }
}

impl Store {
    /// Fetch a single connected subscription without changing the selected
    /// model. Callers can query multiple accounts independently.
    pub async fn account_quota(&self, provider: &str) -> Result<AccountQuota> {
        ensure!(
            matches!(provider, "chatgpt" | "copilot" | "antigravity"),
            "No subscription quota for this provider"
        );
        ensure!(
            self.home.join(format!("{provider}.json")).is_file(),
            "Account is disconnected"
        );
        let cache: V = if provider == "copilot" {
            read(&self.home.join("copilot.json"))
        } else {
            credentials(self, provider).await
        }
        .map_err(|_| anyhow::anyhow!("Could not read login. Reconnect in Accounts."))?;
        let query = async {
            if provider == "antigravity" {
                let body = json!({"project":field(&cache,"project")?});
                if let Ok(response) = cloud(&cache, "retrieveUserQuotaSummary", body.clone()).await
                {
                    let snapshot = antigravity(&response);
                    if !snapshot.limits.is_empty() {
                        return Ok(snapshot);
                    }
                }
                let models = cloud(&cache, "fetchAvailableModels", body).await?;
                Ok(antigravity(&models))
            } else {
                let data = send(build_request(provider, &cache)?).await?;
                Ok(if provider == "chatgpt" {
                    chatgpt(&data, now())
                } else {
                    copilot(&data)
                })
            }
        };
        let snapshot = timeout(Duration::from_secs(15), query)
            .await
            .context("Quota request timed out")?
            .map_err(|err: anyhow::Error| {
                match err
                    .downcast_ref::<reqwest::Error>()
                    .and_then(|e| e.status())
                    .map(|s| s.as_u16())
                {
                    Some(401 | 403) => {
                        anyhow::anyhow!("Access denied. Check your login in Accounts.")
                    }
                    Some(429) => anyhow::anyhow!("Rate limited. Try again later."),
                    _ => anyhow::anyhow!("Could not reach the quota service."),
                }
            })?;
        ensure!(
            !snapshot.limits.is_empty(),
            "No limits reported for this account."
        );
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_routes_never_mix_device_model_or_openai_secrets() {
        let cache = json!({"github_token":"fixture-device","access_token":"fixture-model","account_id":"fixture-account"});
        let gh = build_request("copilot", &cache).unwrap().build().unwrap();
        assert_eq!(
            gh.url().as_str(),
            "https://api.github.com/copilot_internal/user"
        );
        assert_eq!(gh.headers()["authorization"], "token fixture-device");
        assert!(gh.headers().get("chatgpt-account-id").is_none());
        let gpt = build_request("chatgpt", &cache).unwrap().build().unwrap();
        assert_eq!(
            gpt.url().as_str(),
            "https://chatgpt.com/backend-api/wham/usage"
        );
        assert_eq!(gpt.headers()["authorization"], "Bearer fixture-model");
        assert_eq!(gpt.headers()["chatgpt-account-id"], "fixture-account");
        assert!(build_request("custom", &cache).is_err());
    }

    #[test]
    fn chatgpt_uses_real_window_lengths_and_reverses_used_percent_once() {
        let account = chatgpt(
            &json!({
                "plan_type":"plus","rate_limit":{
                    "primary_window":{"used_percent":12.5,"limit_window_seconds":18000,"reset_after_seconds":500},
                    "secondary_window":{"used_percent":100,"limit_window_seconds":604800,"reset_at":63000}},
                "credits":{"balance":"2.50"},
                "additional_rate_limits":[{"limit_name":"Extra","rate_limit":{"primary_window":{"used_percent":0,"limit_window_seconds":86400}}}]
            }),
            1000,
        );
        assert_eq!(account.plan.as_deref(), Some("plus"));
        let q = account.limits;
        assert_eq!(q[0].label, "5 hours");
        assert_eq!(
            (q[0].remaining_percent, q[0].resets_at),
            (Some(87.5), Some(1500))
        );
        assert_eq!(q[1].label, "Weekly");
        assert_eq!(
            (q[1].remaining_percent, q[1].resets_at),
            (Some(0.), Some(63000))
        );
        assert_eq!(q[2].label, "Extra · Daily");
        assert_eq!(q[3].remaining, Some(2.5));
        assert!(
            chatgpt(&json!({"rate_limit":{"primary_window":{}}}), 0)
                .limits
                .is_empty()
        );
    }
    #[test]
    fn copilot_preserves_credit_counts_unlimited_and_legacy_quotas() {
        let account = copilot(
            &json!({"copilot_plan":"business","token_based_billing":true,
            "quota_reset_date":"2027-01-01","quota_snapshots":{
               "premium_interactions":{"remaining":5996,"entitlement":10000,"percent_remaining":59.9},
               "chat":{"unlimited":true,"remaining":0},
               "completions":{}
            }}),
        );
        let q = account.limits;
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].label, "AI credits");
        assert_eq!(q[0].remaining, Some(5996.));
        assert_eq!(q[0].remaining_percent, Some(59.9));
        assert_eq!(q[0].resets_at, Some(1798761600));
        assert!(q[1].unlimited && q[1].remaining.is_none());
        let legacy = copilot(
            &json!({"quota_snapshots":{"premium_interactions":{"entitlement":300,"used":75}}}),
        );
        assert_eq!(legacy.limits[0].label, "Premium requests");
        assert_eq!(legacy.limits[0].remaining_percent, Some(75.));
        assert!(
            copilot(&json!({"quota_snapshots":{"premium_interactions":{"entitlement":0}}}))
                .limits
                .is_empty()
        );
    }
    #[test]
    fn antigravity_shows_each_group_window_and_never_guesses_from_reset_time() {
        let q=antigravity(&json!({"groups":[
            {"displayName":"Gemini Models","buckets":[
                {"bucketId":"gemini-5h","window":"5h","remainingFraction":1,"resetTime":"2027-01-01T00:00:00Z"},
                {"bucketId":"gemini-weekly","window":"weekly","remainingFraction":0.4,"resetTime":"2027-01-01T05:30:00+05:30"}]},
            {"buckets":[{"bucketId":"3p-5h","remainingFraction":0},{"bucketId":"3p-weekly"}]}]})).limits;
        assert_eq!(q.len(), 3);
        assert_eq!(q[0].label, "Gemini · 5 hours");
        assert!(q[0].resets_at.is_none());
        assert_eq!(q[1].label, "Gemini · Weekly");
        assert_eq!(
            (q[1].remaining_percent, q[1].resets_at),
            (Some(40.), Some(1798761600))
        );
        assert_eq!(q[2].label, "Claude and GPT · 5 hours");
        assert_eq!(q[2].remaining_percent, Some(0.));
        let fallback = antigravity(&json!({"models":{
            "claude-preview":{"quotaInfo":{"remainingFraction":0.5,"resetTime":"2027-01-01T00:00:00Z"}},
            "gemini-missing":{},"gemini-image":{"quotaInfo":{"remainingFraction":1}}
        }}));
        assert_eq!(fallback.limits.len(), 1);
        assert_eq!(fallback.limits[0].label, "claude-preview");
        assert_eq!(fallback.limits[0].remaining_percent, Some(50.));
    }

    #[tokio::test]
    async fn absent_accounts_do_not_request_or_create_credentials() {
        let (_dir, b, _) = crate::test_provider::setup().await;
        for p in ["chatgpt", "copilot", "antigravity", "../other", "ollama"] {
            assert!(b.store.account_quota(p).await.is_err());
        }
        assert!(!b.store.home.join("chatgpt.json").exists());
    }
}
