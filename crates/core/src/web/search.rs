//! Keyless providers share the same bounded, DNS-pinned transport as web_read.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::StatusCode;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Engine {
    DuckDuckGo,
    YahooJapan,
    BingNews,
    Bing,
    Brave,
}

struct Search<'a> {
    query: &'a str,
    site: String,
    recency: String,
    max: usize,
}

impl<'a> Search<'a> {
    fn new(a: &'a V) -> Result<Self> {
        let query = a["query"].as_str().context("Missing query")?.trim();
        ensure!(!query.is_empty(), "Search query cannot be empty");
        let site = a["site"].as_str().unwrap_or("").trim().to_ascii_lowercase();
        ensure!(
            site.is_empty()
                || site.contains('.')
                    && site.split('.').all(|label| !label.is_empty()
                        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')),
            "Specify a domain such as docs.rs"
        );
        let recency = a["recency"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        ensure!(
            matches!(recency.as_str(), "" | "d" | "w" | "m" | "y"),
            "Use d, w, m or y"
        );
        Ok(Self {
            query,
            site,
            recency,
            max: a["max_results"].as_u64().unwrap_or(5).clamp(1, 10) as usize,
        })
    }

    fn url(&self, engine: Engine) -> Url {
        let base = match engine {
            Engine::DuckDuckGo => "https://html.duckduckgo.com/html/",
            Engine::YahooJapan => "https://search.yahoo.co.jp/search",
            Engine::BingNews => "https://www.bing.com/news/search",
            Engine::Bing => "https://www.bing.com/search",
            Engine::Brave => "https://search.brave.com/search",
        };
        let mut url = Url::parse(base).unwrap();
        let q = if self.site.is_empty() {
            self.query.to_owned()
        } else {
            format!("{} site:{}", self.query, self.site)
        };
        let mut params = url.query_pairs_mut();
        params.append_pair(
            if engine == Engine::YahooJapan {
                "p"
            } else {
                "q"
            },
            &q,
        );
        if !self.recency.is_empty() {
            let df = &self.recency;
            match engine {
                Engine::YahooJapan => unreachable!("unfiltered searches only"),
                Engine::DuckDuckGo => {
                    params.append_pair("df", df);
                }
                Engine::Brave => {
                    params.append_pair("tf", &format!("p{df}"));
                }
                Engine::Bing => {
                    let filter = match df.as_str() {
                        "d" => "ez1".into(),
                        "w" => "ez2".into(),
                        "m" => "ez3".into(),
                        _ => {
                            let day = now() / 86400;
                            format!("ez5_{}_{day}", day.saturating_sub(365))
                        }
                    };
                    params.append_pair("filters", &format!("ex1:\"{filter}\""));
                }
                Engine::BingNews => {
                    let interval = match df.as_str() {
                        "d" => 7,
                        "w" => 8,
                        "m" => 9,
                        _ => unreachable!("yearly searches use web providers"),
                    };
                    params.append_pair("qft", &format!(r#"interval="{interval}""#));
                }
            }
        }
        drop(params);
        url
    }

    fn engines(&self) -> Vec<Engine> {
        use Engine::*;
        let mut engines = if self.recency.is_empty() {
            vec![DuckDuckGo, YahooJapan, Bing]
        } else {
            vec![DuckDuckGo, Bing, Brave]
        };
        if self.recency != "y"
            && self
                .query
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| {
                    word.eq_ignore_ascii_case("news") || word.eq_ignore_ascii_case("headlines")
                })
        {
            engines.insert(0, BingNews);
        }
        engines
    }

    fn rank(&self, hits: Vec<Hit>, engine: Engine) -> Vec<(Url, String)> {
        let mut seen = HashSet::new();
        let words = self.query.to_lowercase();
        let terms = words
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect::<HashSet<_>>();
        let mut candidates = Vec::new();
        for hit in hits {
            let Some(url) = destination(engine, &hit.link) else {
                continue;
            };
            let domain = url.host_str().unwrap_or("").to_owned();
            if !self.site.is_empty()
                && domain != self.site
                && !domain.ends_with(&format!(".{}", self.site))
            {
                continue;
            }
            let title = hit.title.trim();
            if title.is_empty() || !seen.insert(url.clone()) {
                continue;
            }
            let mut text = title.to_owned();
            if !hit.age.is_empty() {
                text.push_str(" · ");
                text.push_str(&hit.age);
            }
            if !hit.description.trim().is_empty() {
                text.push('\n');
                text.push_str(hit.description.trim());
            }
            let lower = format!("{text} {url}").to_lowercase();
            let matched = lower
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| terms.contains(word))
                .collect::<HashSet<_>>()
                .len();
            // The generic Bing search sometimes returns a completely unrelated
            // list. Never pass those pages to the agent as evidence.
            if engine == Engine::Bing && matched < terms.len().div_ceil(4) {
                continue;
            }
            candidates.push((matched, domain, url, text));
        }
        candidates.sort_by_key(|hit| std::cmp::Reverse(hit.0));
        let mut counts = BTreeMap::new();
        candidates
            .into_iter()
            .filter_map(|(_, domain, url, text)| {
                let n = counts.entry(domain).or_insert(0);
                *n += 1;
                (!self.site.is_empty() || *n <= 3).then_some((url, text))
            })
            .take(self.max)
            .collect()
    }
}

#[derive(Default)]
struct Hit {
    title: String,
    link: String,
    description: String,
    age: String,
}

fn destination(engine: Engine, raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let mut url = if engine == Engine::DuckDuckGo {
        Url::parse("https://html.duckduckgo.com/")
            .ok()?
            .join(raw)
            .ok()?
    } else {
        Url::parse(raw).ok()?
    };
    let host = url.host_str()?;
    let param = |name| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if engine == Engine::DuckDuckGo
        && (host == "duckduckgo.com" || host.ends_with(".duckduckgo.com"))
        && url.path().starts_with("/l/")
    {
        url = Url::parse(&param("uddg")?).ok()?;
    } else if engine == Engine::Bing
        && (host == "bing.com" || host.ends_with(".bing.com"))
        && url.path() == "/ck/a"
    {
        let target = param("u")?;
        let bytes = URL_SAFE_NO_PAD
            .decode(target.strip_prefix("a1")?.trim_end_matches('='))
            .ok()?;
        url = Url::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
    }
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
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
    Some(url)
}

fn parse(engine: Engine, status: StatusCode, body: &str) -> Result<Vec<Hit>> {
    let doc = scraper::Html::parse_document(body);
    let select = |s| scraper::Selector::parse(s).unwrap();
    ensure!(
        status != StatusCode::ACCEPTED
            && doc
                .select(&select(
                    ".anomaly-modal, #challenge-form, #captcha-form, #b_captcha"
                ))
                .next()
                .is_none(),
        "human verification required"
    );
    let (row, title, description) = match engine {
        Engine::DuckDuckGo => (".result", ".result__a[href]", ".result__snippet"),
        Engine::BingNews => (
            ".news-card-body, .fc_cal_item",
            "a.title[href], a.ns-hero-link[href]",
            ".snippet",
        ),
        Engine::YahooJapan => ("#web ol > li", "a[href]", "a + div"),
        Engine::Bing => ("li.b_algo", "h2 a[href]", ".b_caption p"),
        Engine::Brave => (
            "[data-type=web]",
            "a[href]",
            ".snippet .content, .snippet-description",
        ),
    };
    let title = select(title);
    let description = select(description);
    let age = select(".ns_sc_tm");
    let brave_title = select(".title");
    let mut hits = vec![];
    for node in doc.select(&select(row)) {
        let Some(anchor) = node
            .select(&title)
            .find(|a| engine != Engine::Brave || a.select(&brave_title).next().is_some())
        else {
            continue;
        };
        let label = if engine == Engine::Brave {
            anchor.select(&brave_title).next().unwrap_or(anchor)
        } else {
            anchor
        };
        hits.push(Hit {
            title: anchor
                .value()
                .attr("aria-label")
                .map(str::to_owned)
                .unwrap_or_else(|| label.text().collect()),
            link: anchor.value().attr("href").unwrap_or("").to_owned(),
            description: node
                .select(&description)
                .next()
                .map(|n| n.text().collect())
                .unwrap_or_default(),
            age: node
                .select(&age)
                .next()
                .map(|n| n.text().collect())
                .unwrap_or_default(),
        });
    }
    ensure!(
        !hits.is_empty()
            || doc
                .select(&select(
                    ".no-results, .no-results__message, #no-results, .b_no"
                ))
                .next()
                .is_some(),
        "unrecognized search page"
    );
    Ok(hits)
}

fn failure_reason(error: anyhow::Error) -> (String, bool) {
    // Do not repeat the search URL or query in transport errors.
    if let Some(err) = error.downcast_ref::<reqwest::Error>() {
        let transient = err.is_timeout()
            || err.is_connect()
            || err.status().is_some_and(|s| s.is_server_error());
        let reason = err
            .status()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "connection failed".into());
        return (reason, transient);
    }
    let transient = error.downcast_ref::<std::io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::ConnectionReset
        )
    });
    (error.to_string(), transient)
}

async fn request(engine: Engine, url: Url) -> Result<Vec<Hit>> {
    let (_, status, body) = get(url).await?;
    parse(engine, status, &body)
}

// Try another index immediately on a challenge, rate limit or changed layout.
// Retry a single transient network failure only if every index came up short.
async fn find<F, Fut>(search: Search<'_>, mut fetch: F) -> Result<Vec<(Url, String)>>
where
    F: FnMut(Engine, Url) -> Fut,
    Fut: Future<Output = Result<Vec<Hit>>>,
{
    let mut failures = Vec::new();
    let mut empty = false;
    let mut engines = std::collections::VecDeque::from(search.engines());
    let mut retry_queued = false;
    let end = tokio::time::Instant::now() + Duration::from_secs(16);
    while let Some(engine) = engines.pop_front() {
        let deadline = end.min(tokio::time::Instant::now() + Duration::from_secs(5));
        if deadline <= tokio::time::Instant::now() {
            break;
        }
        let (failure, transient) =
            match tokio::time::timeout_at(deadline, fetch(engine, search.url(engine))).await {
                Ok(Ok(hits)) => {
                    let results = search.rank(hits, engine);
                    if !results.is_empty() {
                        return Ok(results);
                    }
                    empty = true;
                    continue;
                }
                Ok(Err(e)) => failure_reason(e),
                Err(_) => ("timed out".into(), true),
            };
        if transient && !retry_queued {
            engines.push_back(engine);
            retry_queued = true;
        }
        failures.push(format!("{engine:?}: {failure}"));
    }
    if empty {
        return Ok(vec![]);
    }
    bail!("Search providers unavailable. {}", failures.join(" · "))
}

pub(super) async fn search(a: &V) -> Result<Vec<(Url, String)>> {
    find(Search::new(a)?, request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use Engine::*;

    #[test]
    fn normalizes_redirects_before_domain_and_duplicate_checks() {
        let args = json!({"query":"read", "site":"Example.org"});
        let search = Search::new(&args).unwrap();
        let html = [
            "//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.example.org%2Fread",
            "https://docs.example.org/read?utm_source=a#anchor",
            "https://fakeexample.org/",
            "javascript:alert(1)",
        ].map(|u| format!("<div class='result'><a class='result__a' href='{u}'>Read</a><span class='result__snippet'>Example</span></div>")).join("");
        let rows = search.rank(
            parse(DuckDuckGo, StatusCode::OK, &html).unwrap(),
            DuckDuckGo,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.as_str(), "https://docs.example.org/read");
        assert_eq!(rows[0].1, "Read\nExample");
        let link = format!(
            "https://www.bing.com/ck/a?u=a1{}",
            URL_SAFE_NO_PAD.encode("https://docs.example.org/read")
        );
        assert_eq!(destination(Bing, &link).unwrap(), rows[0].0);
        assert!(destination(Bing, "https://www.bing.com/ck/a?u=bad").is_none());
    }

    #[test]
    fn keeps_recency_and_site_filters_on_each_provider() {
        let args = json!({"query":"Rust news","site":"docs.rs","recency":"W"});
        let search = Search::new(&args).unwrap();
        assert_eq!(search.engines(), [BingNews, DuckDuckGo, Bing, Brave]);
        for (engine, filter, value) in [
            (BingNews, "qft", r#"interval="8""#),
            (DuckDuckGo, "df", "w"),
            (Bing, "filters", r#"ex1:"ez2""#),
            (Brave, "tf", "pw"),
        ] {
            let url = search.url(engine);
            let params = url.query_pairs().collect::<BTreeMap<_, _>>();
            assert_eq!(params["q"], "Rust news site:docs.rs");
            assert_eq!(params[filter], value);
        }
        let args = json!({"query":"news","recency":"y"});
        assert!(!Search::new(&args).unwrap().engines().contains(&BingNews));
        for args in [
            json!({"query":" "}),
            json!({"query":"test","site":"doc.rs/path"}),
            json!({"query":"test","recency":"never"}),
        ] {
            assert!(Search::new(&args).is_err());
        }
    }

    #[test]
    fn news_and_web_providers_extract_direct_links_and_summaries() {
        for (engine, html) in [
            (
                BingNews,
                "<div class='news-card-body'><div class='ns_sc_tm'>2h</div><a class='title' href='https://example.org/'><h2>Rust</h2></a><div class='snippet'>Update</div></div>",
            ),
            (
                Bing,
                "<li class='b_algo'><h2><a href='https://example.org/'>Rust</a></h2><div class='b_caption'><p>Update</p></div></li>",
            ),
            (
                Brave,
                "<div data-type='web'><a href='#'>Other</a><a href='https://example.org/'><div class='title'>Rust</div></a><div class='snippet-description'>Update</div></div>",
            ),
            (
                YahooJapan,
                "<div id='web'><ol><li><a href='https://example.org/'><b>Rust</b></a><div>Update</div></li></ol></div>",
            ),
        ] {
            let hits = parse(engine, StatusCode::OK, html).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].title, "Rust");
            assert_eq!(hits[0].link, "https://example.org/");
            assert_eq!(hits[0].description, "Update");
            if engine == BingNews {
                assert_eq!(hits[0].age, "2h");
            }
        }
    }

    #[test]
    fn limits_repeated_hosts_and_rejects_unrelated_fallbacks() {
        let args = json!({"query":"ratatui example","max_results":4});
        let search = Search::new(&args).unwrap();
        let rows = search.rank(
            ["a", "a", "a", "a", "b", "c"]
                .iter()
                .enumerate()
                .map(|(i, host)| Hit {
                    title: "Ratatui".into(),
                    link: format!("https://{host}.example.org/{i}"),
                    ..Default::default()
                })
                .collect(),
            Bing,
        );
        assert_eq!(rows.len(), 4);
        assert_eq!(rows.last().unwrap().0.host_str(), Some("b.example.org"));
        assert!(
            search
                .rank(
                    vec![Hit {
                        title: "Unrelated".into(),
                        link: "https://unrelated.org/".into(),
                        ..Default::default()
                    }],
                    Bing
                )
                .is_empty()
        );
    }

    #[tokio::test]
    async fn verification_fails_over_without_retrying_or_calling_unused_engines() {
        let args = json!({"query":"Rust"});
        let mut calls = vec![];
        let rows=find(Search::new(&args).unwrap(), |engine,url|{
            calls.push(engine);
            async move {
                match engine {
                    DuckDuckGo=>parse(engine, StatusCode::ACCEPTED, "Verify"),
                    YahooJapan=>{
                        assert_eq!(url.query(),Some("p=Rust"));
                        parse(engine,StatusCode::OK,"<div id='web'><ol><li><a href='https://example.org/'>Rust</a></li></ol></div>")
                    },
                    _=>panic!("should have stopped after the first match"),
                }
            }
        }).await.unwrap();
        assert_eq!(calls, [DuckDuckGo, YahooJapan]);
        assert_eq!(rows[0].0.as_str(), "https://example.org/");
    }

    #[tokio::test]
    async fn a_transient_failure_gets_one_retry_after_fallbacks() {
        let args = json!({"query":"Rust"});
        let mut calls = vec![];
        let result = find(Search::new(&args).unwrap(), |engine, _| {
            calls.push(engine);
            async { Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset).into()) }
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls, [DuckDuckGo, YahooJapan, Bing, DuckDuckGo]);
    }

    #[tokio::test]
    async fn distinguishes_challenges_layout_changes_and_empty_searches() {
        let args = json!({"query":"test"});
        let err = find(Search::new(&args).unwrap(), |engine, _| async move {
            parse(engine, StatusCode::OK, "<form id='challenge-form'></form>")
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("DuckDuckGo: human verification required") && err.contains("Bing:"));
        assert!(parse(DuckDuckGo, StatusCode::OK, "<main></main>").is_err());
        let rows = find(Search::new(&args).unwrap(), |engine, _| async move {
            parse(engine, StatusCode::OK, "<div class='no-results'></div>")
        })
        .await
        .unwrap();
        assert!(rows.is_empty());
    }
}
