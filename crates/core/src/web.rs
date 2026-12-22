//! Search and read public pages. Resolve each hop once and pin the checked
//! addresses to the HTTP client so a redirect cannot target a local service.
use super::*;
use reqwest::Url;
use std::net::IpAddr;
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
async fn get(mut url: Url) -> Result<(Url, String)> {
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
        return Ok((url, String::from_utf8_lossy(&bytes).into_owned()));
    }
    bail!("Too many redirects")
}
async fn read_page(url: Url, max: usize) -> Result<String> {
    let (url, html) = get(url).await?;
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
    Ok(format!("{url}\n{}", clip(text.trim(), max)))
}
fn results(html: &str, site: &str, query: &str, max: usize) -> Vec<(Url, String)> {
    let doc = scraper::Html::parse_document(html);
    let title = scraper::Selector::parse(".result__a").unwrap();
    let description = scraper::Selector::parse(".result__snippet").unwrap();
    let mut candidates = vec![];
    let mut seen = std::collections::HashSet::new();
    let terms = query.to_lowercase();
    let base = Url::parse("https://html.duckduckgo.com/").unwrap();
    for node in doc.select(&scraper::Selector::parse(".result").unwrap()) {
        let Some(anchor) = node.select(&title).next() else {
            continue;
        };
        let Ok(link) = base.join(anchor.value().attr("href").unwrap_or("")) else {
            continue;
        };
        let mut url = link
            .query_pairs()
            .find(|(k, _)| k == "uddg")
            .and_then(|(_, v)| Url::parse(&v).ok())
            .unwrap_or(link);
        let domain = url.host_str().unwrap_or("").to_owned();
        if !site.is_empty() && domain != site && !domain.ends_with(&format!(".{site}")) {
            continue;
        }
        url.set_fragment(None);
        let pairs = url
            .query_pairs()
            .filter(|(k, _)| !k.starts_with("utm_") && !matches!(k.as_ref(), "fbclid" | "gclid"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect::<Vec<_>>();
        url.set_query(None);
        if !pairs.is_empty() {
            url.query_pairs_mut().extend_pairs(pairs);
        }
        if !seen.insert(url.clone()) {
            continue;
        }
        let label = anchor.text().collect::<String>();
        let snippet = node
            .select(&description)
            .next()
            .map(|n| n.text().collect::<String>())
            .unwrap_or_default();
        let text = format!("{label}\n{snippet}");
        let lower = text.to_lowercase();
        let score = terms
            .split_whitespace()
            .filter(|q| lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == *q))
            .count();
        candidates.push((score, domain, url, text));
    }
    candidates.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut counts = BTreeMap::new();
    candidates
        .into_iter()
        .filter_map(|(_, domain, url, text)| {
            let n = counts.entry(domain).or_insert(0);
            *n += 1;
            (!site.is_empty() || *n <= 3).then_some((url, text))
        })
        .take(max)
        .collect()
}
pub async fn run(n: &str, a: &V) -> Result<String> {
    if n == "web_read" {
        return read_page(
            Url::parse(a["url"].as_str().context("Missing URL")?)?,
            a["max_length"].as_u64().unwrap_or(20000).clamp(1000, 50000) as usize,
        )
        .await;
    }
    let query = a["query"].as_str().context("Missing query")?;
    let site = a["site"].as_str().unwrap_or("").to_lowercase();
    ensure!(
        site.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'),
        "Specify a domain"
    );
    let q = if site.is_empty() {
        query.into()
    } else {
        format!("{query} site:{site}")
    };
    let mut url = Url::parse("https://html.duckduckgo.com/html/")?;
    url.query_pairs_mut().append_pair("q", &q);
    if let Some(df) = a["recency"].as_str().filter(|s| !s.is_empty()) {
        ensure!(matches!(df, "d" | "w" | "m" | "y"), "Use d, w, m or y");
        url.query_pairs_mut().append_pair("df", df);
    }
    let (_, html) = get(url).await?;
    let rows = results(
        &html,
        &site,
        query,
        a["max_results"].as_u64().unwrap_or(5).clamp(1, 10) as usize,
    );
    ensure!(
        !rows.is_empty(),
        "No results or search provider unavailable"
    );
    let fetch = a["fetch_top"].as_u64().unwrap_or(0).min(3) as usize;
    let output = futures::future::join_all(rows.into_iter().enumerate().map(
        |(i, (url, text))| async move {
            let detail = if i < fetch {
                read_page(url.clone(), 4000)
                    .await
                    .unwrap_or_else(|e| format!("Read failed: {e}"))
            } else {
                String::new()
            };
            format!("{text}\n{url}\n{detail}")
        },
    ))
    .await;
    Ok(output.join("\n\n"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_urls_and_duplicate_hits() {
        for ip in ["127.0.0.1", "169.254.169.254", "::1", "::ffff:192.168.1.2"] {
            assert!(!public(ip.parse().unwrap()))
        }
        let html = [
            "https://docs.example.org/path",
            "https://docs.example.org/path?utm_source=a",
            "https://fakeexample.org/",
        ]
        .map(|u| format!("<div class='result'><a class='result__a' href='{u}'>A</a></div>"))
        .join("");
        assert_eq!(results(&html, "example.org", "a", 10).len(), 1)
    }
}
