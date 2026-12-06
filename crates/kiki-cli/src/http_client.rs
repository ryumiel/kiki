//! HTTP client wrapper for communicating with the running Core server.

use std::io::Read;
use std::time::Duration;

use crate::error::HttpClientError;

/// HTTP client for the Core REST API.
///
/// Wraps [`ureq::Agent`] with convenience methods for JSON GET/POST
/// against the Core HTTP server. The host and port are sourced from
/// `core.bind-addr` / `core.http-port` in the config registry
/// (defaults: `127.0.0.1:7201`) — callers resolve a `NetworkConfig`
/// snapshot and pass `NetworkConfig::dial_host()` + `http_port` to
/// `CoreClient::new`, keeping CLI dial targets aligned with whatever
/// Core actually bound.
///
/// Callers must NOT pass `bind_host` directly: wildcard binds (`0.0.0.0`)
/// are valid to listen on but not to dial. `dial_host()` owns the
/// wildcard → loopback rewrite and preserves specific LAN IPs unchanged.
pub struct CoreClient {
    agent: ureq::Agent,
    host: String,
    port: u16,
    token: Option<String>,
}

impl CoreClient {
    /// Create a new CoreClient targeting the given host:port.
    pub fn new(host: &str, port: u16) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .build();
        let agent: ureq::Agent = config.into();
        Self {
            agent,
            host: host.to_string(),
            port,
            token: None,
        }
    }

    /// Set the IPC auth token for authenticated requests.
    pub fn with_token(mut self, token: Option<String>) -> Self {
        self.token = token;
        self
    }

    /// Base URL for the Core HTTP server.
    pub fn base_url(&self) -> String {
        if self.host.contains(':') {
            format!("http://[{}]:{}", self.host, self.port)
        } else {
            format!("http://{}:{}", self.host, self.port)
        }
    }

    /// GET a JSON response from the given path.
    pub fn get_json(&self, path: &str) -> Result<serde_json::Value, HttpClientError> {
        let target = format!("{}{}", self.base_url(), path);
        let mut req = self.agent.get(&target);
        if let Some(token) = &self.token {
            req = req.header("Authorization", &format!("Bearer {}", token));
        }
        let resp = req
            .call()
            .map_err(|e| HttpClientError::request("GET", target.clone(), e))?;
        read_json_body(resp, target)
    }

    /// GET a JSON response with query parameters.
    pub fn get_json_with_query(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<serde_json::Value, HttpClientError> {
        let query: String = params
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("&");
        let target = if query.is_empty() {
            format!("{}{}", self.base_url(), path)
        } else {
            format!("{}{}?{}", self.base_url(), path, query)
        };
        let mut req = self.agent.get(&target);
        if let Some(token) = &self.token {
            req = req.header("Authorization", &format!("Bearer {}", token));
        }
        let resp = req
            .call()
            .map_err(|e| HttpClientError::request("GET", target.clone(), e))?;
        read_json_body(resp, target)
    }

    /// POST a JSON body and return the JSON response.
    pub fn post_json(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, HttpClientError> {
        let target = format!("{}{}", self.base_url(), path);
        let mut req = self.agent.post(&target);
        if let Some(token) = &self.token {
            req = req.header("Authorization", &format!("Bearer {}", token));
        }
        let resp = req
            .send_json(body)
            .map_err(|e| HttpClientError::request("POST", target.clone(), e))?;
        read_json_body(resp, target)
    }

    /// Send one authenticated tool request without following redirects.
    pub fn tool_request(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> anyhow::Result<serde_json::Value> {
        let token = self.token.as_deref().ok_or_else(|| {
            anyhow::anyhow!("Core IPC token is unavailable; start Core or set the IPC token")
        })?;
        let target = format!("{}{}", self.base_url(), path);
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        let agent: ureq::Agent = config.into();
        let result = if let Some(body) = body {
            agent
                .post(&target)
                .header("Authorization", &format!("Bearer {token}"))
                .send_json(body)
        } else {
            agent
                .get(&target)
                .header("Authorization", &format!("Bearer {token}"))
                .call()
        };
        let response = result.map_err(|error| {
            if method == "POST" {
                anyhow::anyhow!(
                    "Core tool response was lost; execution outcome is unknown: {error}"
                )
            } else {
                anyhow::anyhow!("Core tool request failed: {error}")
            }
        })?;
        let status = response.status();
        let mut bytes = String::new();
        response.into_body().into_reader().read_to_string(&mut bytes).map_err(|error| {
            if method == "POST" {
                anyhow::anyhow!("Core tool response could not be read; execution outcome is unknown: {error}")
            } else {
                anyhow::anyhow!("Core tool response could not be read: {error}")
            }
        })?;
        if !status.is_success() {
            if method == "POST" && (status.is_server_error() || status.is_redirection()) {
                anyhow::bail!("Core tool request returned HTTP {status}; execution outcome may be unknown: {bytes}");
            }
            anyhow::bail!("Core tool request returned HTTP {status}: {bytes}");
        }
        serde_json::from_str(&bytes).map_err(|error| {
            if method == "POST" {
                anyhow::anyhow!(
                    "Core tool response was invalid; execution outcome is unknown: {error}"
                )
            } else {
                anyhow::anyhow!("Core tool response was invalid: {error}")
            }
        })
    }

    /// Check whether the Core server is reachable.
    ///
    /// Uses `/health` which is exempt from auth, so this works even
    /// when the client has no token configured.
    pub fn is_core_running(&self) -> bool {
        let target = format!("{}/health", self.base_url());
        self.agent.get(&target).call().is_ok()
    }

    /// Open an SSE (Server-Sent Events) stream from the given path.
    ///
    /// Returns a boxed reader that yields SSE events. The caller is
    /// responsible for reading and parsing the event stream.
    pub fn get_sse(&self, path: &str) -> Result<Box<dyn Read + Send + Sync>, HttpClientError> {
        let target = format!("{}{}", self.base_url(), path);
        let config = ureq::Agent::config_builder().timeout_global(None).build();
        let streaming_agent: ureq::Agent = config.into();
        let mut req = streaming_agent
            .get(&target)
            .header("Accept", "text/event-stream");
        if let Some(token) = &self.token {
            req = req.header("Authorization", &format!("Bearer {}", token));
        }
        let resp = req
            .call()
            .map_err(|e| HttpClientError::request("GET", target, e))?;
        Ok(Box::new(resp.into_body().into_reader()))
    }
}

fn read_json_body(
    response: ureq::http::Response<ureq::Body>,
    path: String,
) -> Result<serde_json::Value, HttpClientError> {
    let mut reader = response.into_body().into_reader();
    let mut body = String::new();
    reader
        .read_to_string(&mut body)
        .map_err(|e| HttpClientError::body_read(path.clone(), e))?;
    serde_json::from_str(&body).map_err(|e| HttpClientError::json(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_construction() {
        let client = CoreClient::new("192.168.1.10", 8080);
        assert_eq!(client.base_url(), "http://192.168.1.10:8080");
    }

    #[test]
    fn base_url_default_values() {
        let client = CoreClient::new("127.0.0.1", 7201);
        assert_eq!(client.base_url(), "http://127.0.0.1:7201");
    }

    #[test]
    fn base_url_ipv6_localhost() {
        let client = CoreClient::new("::1", 7201);
        assert_eq!(client.base_url(), "http://[::1]:7201");
    }

    #[test]
    fn base_url_ipv6_link_local_with_zone() {
        let client = CoreClient::new("fe80::1%25eth0", 7201);
        assert_eq!(client.base_url(), "http://[fe80::1%25eth0]:7201");
    }

    #[test]
    fn base_url_custom_host_and_port() {
        let client = CoreClient::new("10.0.0.1", 9999);
        assert_eq!(client.base_url(), "http://10.0.0.1:9999");
    }
}
