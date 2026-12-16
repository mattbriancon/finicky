//! Short URL resolver: follows up to 3 redirects with a 500 ms timeout for known shortener domains.

use crate::logger;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;
use ureq::{Agent, ResponseExt};
use url::Url;

const SHORTENER_DOMAINS_JSON: &str = include_str!("shortener_domains.json");

fn shortener_domains() -> &'static [String] {
    static DOMAINS: OnceLock<Vec<String>> = OnceLock::new();
    DOMAINS.get_or_init(|| {
        serde_json::from_str::<Vec<String>>(SHORTENER_DOMAINS_JSON).unwrap_or_default()
    })
}

/// Resolves a potentially shortened URL to its final destination by following HTTP redirects.
pub fn resolve_url(original_url: &str) -> Result<String, String> {
    let parsed = Url::parse(original_url).map_err(|e| format!("failed to parse URL: {e}"))?;
    let host = parsed.host_str().unwrap_or("");
    let is_short = shortener_domains()
        .iter()
        .any(|domain| host.ends_with(domain.as_str()));

    if !is_short {
        return Ok(original_url.to_string());
    }

    logger::debug(
        "URL host looks like a short URL",
        &[("host", Value::String(host.to_string()))],
    );

    let config = Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(500)))
        .max_redirects(3)
        .max_redirects_will_error(true)
        .http_status_as_error(false)
        .user_agent("Finicky/4.0")
        .build();
    let agent: Agent = config.into();

    // Make a HEAD request first to follow redirects without downloading content.
    match agent.head(original_url).call() {
        Ok(resp) => {
            if resp.status().as_u16() == 200 {
                let final_url = resp.get_uri().to_string();
                logger::debug(
                    "Got a successful response",
                    &[("url", Value::String(final_url.clone()))],
                );
                return Ok(final_url);
            }
        }
        Err(err) => {
            logger::debug(
                "Failed to make HEAD request",
                &[
                    ("url", Value::String(original_url.to_string())),
                    ("error", Value::String(err.to_string())),
                ],
            );
        }
    }

    // If HEAD request failed, try GET as fallback.
    let resp = agent
        .get(original_url)
        .call()
        .map_err(|e| format!("failed to make GET request: {e}"))?;
    if resp.status().as_u16() == 200 {
        let final_url = resp.get_uri().to_string();
        logger::debug(
            "Got a successful response",
            &[("url", Value::String(final_url.clone()))],
        );
        return Ok(final_url);
    }

    Err("failed to resolve URL: no response received".to_string())
}
