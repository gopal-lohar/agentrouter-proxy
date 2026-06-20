use std::env;

const DEFAULT_BASE_URL: &str = "https://agentrouter.org/v1";
const DEFAULT_BIND_ADDR: &str = "127.0.0.1:4000";

#[derive(Debug, Clone)]
pub struct Config {
    pub api_key: String,
    pub base_url: String,
    pub bind_addr: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let api_key = env::var("AGENTROUTER_API_KEY")
            .map_err(|_| anyhow::anyhow!("AGENTROUTER_API_KEY environment variable is required"))?;

        if api_key.trim().is_empty() {
            anyhow::bail!("AGENTROUTER_API_KEY must not be empty");
        }

        let base_url = env::var("AGENTROUTER_BASE_URL")
            .unwrap_or_else(|_| DEFAULT_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();

        let bind_addr = env::var("PROXY_BIND_ADDR").unwrap_or_else(|_| DEFAULT_BIND_ADDR.to_string());

        Ok(Self {
            api_key,
            base_url,
            bind_addr,
        })
    }
}
