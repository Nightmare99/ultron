//! Public release metadata only. Checking never downloads or runs an executable.
use super::*;
use semver::Version;

const API: &str = "https://api.github.com/repos/Nightmare99/ultron/releases/latest";
const CACHE_TTL: u64 = 300;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub installed: &'static str,
    pub tag_name: String,
    pub url: String,
    pub update_available: bool,
}

impl Release {
    fn from_tag(tag: &str, installed: &'static str) -> Result<Self> {
        let version = Version::parse(tag.strip_prefix('v').context("Expected a release tag")?)?;
        ensure!(
            version.pre.is_empty() && version.build.is_empty(),
            "Expected a stable version"
        );
        Ok(Self {
            installed,
            tag_name: tag.into(),
            url: format!("https://github.com/Nightmare99/ultron/releases/tag/{tag}"),
            update_available: version > Version::parse(installed)?,
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Cache {
    checked: u64,
    tag: String,
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

impl Store {
    /// Use a short per-profile cache for interactive startup. Manual checks always
    /// fetch the latest metadata. A corrupt or unwritable cache is non-fatal.
    pub async fn latest_release(&self, refresh: bool) -> Result<Release> {
        self.fetch_release(API, refresh).await
    }

    async fn fetch_release(&self, endpoint: &str, refresh: bool) -> Result<Release> {
        let path = self.home.join("release.json");
        let installed = env!("CARGO_PKG_VERSION");
        if !refresh
            && let Ok(cache) = storage::read::<Cache>(&path)
            && now()
                .checked_sub(cache.checked)
                .is_some_and(|age| age < CACHE_TTL)
            && let Ok(release) = Release::from_tag(&cache.tag, installed)
        {
            return Ok(release);
        }
        let latest: Metadata = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .user_agent(concat!("ultron/", env!("CARGO_PKG_VERSION")))
            .build()?
            .get(endpoint)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        ensure!(
            !latest.draft && !latest.prerelease,
            "Expected a published release"
        );
        let release = Release::from_tag(&latest.tag_name, installed)?;
        let _ = storage::write(
            &path,
            &Cache {
                checked: now(),
                tag: latest.tag_name,
            },
        );
        Ok(release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_stable_tags_and_compares_numerically() {
        for (tag, expected) in [
            ("v0.10.0", true),
            ("v1.0.0", true),
            ("v0.9.2", false),
            ("v0.9.1", false),
        ] {
            assert_eq!(
                Release::from_tag(tag, "0.9.2").unwrap().update_available,
                expected
            );
        }
        for tag in [
            "v1.2.3-rc1",
            "v3.0.1+meta",
            "v1.0.1\ntext",
            "v1.2",
            "garbage",
        ] {
            assert!(Release::from_tag(tag, "0.9.2").is_err());
        }
    }

    #[tokio::test]
    async fn startup_reuses_a_valid_release_but_manual_checks_bypass_the_cache() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into(), temp.path().join("profile")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = [0; 2048];
            let n = stream.read(&mut data).await.unwrap();
            let request = String::from_utf8_lossy(&data[..n]).to_lowercase();
            assert!(request.contains("user-agent: ultron/") && !request.contains("authorization:"));
            let body = r#"{"tag_name":"v9.0.1","draft":false,"prerelease":false}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let path = store.home.join("release.json");
        fs::write(&path, "invalid").unwrap();
        assert_eq!(
            store.fetch_release(&url, false).await.unwrap().tag_name,
            "v9.0.1"
        );
        server.await.unwrap();
        assert_eq!(
            store.fetch_release(&url, false).await.unwrap().tag_name,
            "v9.0.1"
        );
        assert!(store.fetch_release(&url, true).await.is_err());
        storage::write(
            &path,
            &Cache {
                checked: now() - CACHE_TTL,
                tag: "v9.0.1".into(),
            },
        )
        .unwrap();
        assert!(store.fetch_release(&url, false).await.is_err());
    }
}
