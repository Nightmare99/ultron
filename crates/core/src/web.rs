//! Search and read public pages. Resolve each hop once and pin the checked
//! addresses to the HTTP client so a redirect cannot target a local service.
use super::*;
use reqwest::Url;
use std::net::IpAddr;

mod search;

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_broadcast()
                && !v.is_documentation()
                && v.octets()[0] != 0
                && v.octets()[0] < 224
                && !(v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]))
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                public(v4.into())
            } else {
                (v.segments()[0] & 0xe000) == 0x2000
            }
        }
    }
}
async fn get(mut url: Url) -> Result<(Url, reqwest::StatusCode, String)> {
    for _ in 0..6 {
        ensure!(
            matches!(url.scheme(), "https" | "http")
                && url.username().is_empty()
                && url.password().is_none(),
            "Expected a public HTTP(S) URL"
        );
        let host = url
            .host_str()
            .context("Missing host")?
            .trim_matches(['[', ']']);
        let addresses: Vec<_> =
            tokio::net::lookup_host((host, url.port_or_known_default().context("Missing port")?))
                .await?
                .collect();
        ensure!(
            !addresses.is_empty() && addresses.iter().all(|a| public(a.ip())),
            "Blocked local/private address"
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .resolve_to_addrs(host, &addresses)
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Mozilla/5.0 Ultron/0.1")
            .build()?;
        let mut res = client.get(url.clone()).send().await?.error_for_status()?;
        if res.status().is_redirection() {
            url = url.join(
                res.headers()
                    .get("location")
                    .context("Missing redirect")?
                    .to_str()?,
            )?;
            continue;
        }
        ensure!(
            !res.headers()
                .get("content-type")
                .is_some_and(|v| v.as_bytes().starts_with(b"application/pdf")),
            "Use read_file for local PDFs"
        );
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= 5_000_000, "Page exceeds 5 MB");
            bytes.extend_from_slice(&chunk)
        }
        return Ok((
            url,
            res.status(),
            String::from_utf8_lossy(&bytes).into_owned(),
        ));
    }
    bail!("Too many redirects")
}
async fn read_page(url: Url, max: usize) -> Result<(Url, String)> {
    let (url, _, html) = get(url).await?;
    let text = if html.contains('<') {
        let doc = scraper::Html::parse_document(&html);
        let main = doc
            .select(&scraper::Selector::parse("main,article,[role=main]").unwrap())
            .max_by_key(|e| e.text().map(str::len).sum::<usize>())
            .map(|e| e.html())
            .unwrap_or(html);
        htmd::HtmlToMarkdown::builder()
            .skip_tags(vec![
                "nav", "aside", "footer", "script", "style", "form", "noscript",
            ])
            .build()
            .convert(&main)?
    } else {
        html
    };
    Ok((url, clip(text.trim(), max)))
}
pub async fn run(n: &str, a: &V) -> Result<String> {
    if n == "web_read" {
        let (url, body) = read_page(
            Url::parse(a["url"].as_str().context("Missing URL")?)?,
            a["max_length"].as_u64().unwrap_or(20000).clamp(1000, 50000) as usize,
        )
        .await?;
        return Ok(format!("{url}\n{body}"));
    }
    let rows = search::search(a).await?;
    if rows.is_empty() {
        return Ok("No matching pages found for this query and filters.".into());
    }
    let fetch = a["fetch_top"].as_u64().unwrap_or(0).min(3) as usize;
    let output = futures::future::join_all(rows.into_iter().enumerate().map(
        |(i, (url, text))| async move {
            if i >= fetch {
                return format!("{text}\n{url}");
            }
            match read_page(url.clone(), 4000).await {
                Ok((page_url, body)) => format!("{text}\n{page_url}\n{body}"),
                Err(e) => format!("{text}\n{url}\nRead failed: {e}"),
            }
        },
    ))
    .await;
    Ok(output.join("\n\n"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_urls_are_private() {
        for ip in ["127.0.0.1", "169.254.169.254", "::1", "::ffff:192.168.1.2"] {
            assert!(!public(ip.parse().unwrap()))
        }
    }
}
