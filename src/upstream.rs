use std::time::Duration;

use reqwest::{
    Client,
    header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE},
};

use crate::config::Config;

/// Reusable upstream HTTP client.
///
/// All identity headers (User-Agent, Stainless tracing, Roo identifiers) are
/// configured once as `default_headers` on the underlying [`reqwest::Client`].
/// The reference JS implementation duplicated these values for every endpoint;
/// here they live in exactly one place.
#[derive(Clone)]
pub struct Upstream {
    client: Client,
    base_url: String,
    api_key: String,
}

impl Upstream {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let mut headers = HeaderMap::new();
        for (name, value) in default_identity_headers() {
            headers.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

        let auth_value = format!("Bearer {}", config.api_key);
        let mut auth = HeaderValue::from_str(&auth_value)
            .map_err(|_| anyhow::anyhow!("API key contains invalid header characters"))?;
        auth.set_sensitive(true);
        headers.insert(AUTHORIZATION, auth);

        let client = Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(15))
            .pool_idle_timeout(Some(Duration::from_secs(90)))
            // No total request timeout: chat completion streams can be long-lived.
            .build()?;

        Ok(Self {
            client,
            base_url: config.base_url.clone(),
            api_key: config.api_key.clone(),
        })
    }

    pub fn url(&self, path: &str) -> String {
        let trimmed = path.trim_start_matches('/');
        format!("{}/{}", self.base_url, trimmed)
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Exposed for diagnostics; never logged.
    #[allow(dead_code)]
    pub fn api_key(&self) -> &str {
        &self.api_key
    }
}

/// Identity headers sent on every upstream request.
///
/// Mirrors the OpenAI Node SDK's "Stainless" defaults plus the Roo-Code
/// referrer block. Centralized here so handlers don't restate them.
fn default_identity_headers() -> &'static [(&'static str, &'static str)] {
    &[
        ("http-referer", "https://github.com/RooVetGit/Roo-Cline"),
        ("x-title", "Roo Code"),
        ("user-agent", "RooCode/3.54.0"),
        ("x-stainless-arch", "x64"),
        ("x-stainless-lang", "js"),
        ("x-stainless-os", "Windows"),
        ("x-stainless-package-version", "5.12.2"),
        ("x-stainless-retry-count", "0"),
        ("x-stainless-runtime", "node"),
        ("x-stainless-runtime-version", "v20.0.0"),
    ]
}
