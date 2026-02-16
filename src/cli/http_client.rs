//! HTTP client wrapper for communicating with the running Core server.

use std::io::Read;
use std::time::Duration;

/// HTTP client for the Core REST API.
///
/// Wraps [`ureq::Agent`] with convenience methods for JSON GET/POST
/// against the Core HTTP server (default: `127.0.0.1:7201`).
pub struct CoreClient {
    agent: ureq::Agent,
    host: String,
    port: u16,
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
        }
    }

    /// Base URL for the Core HTTP server.
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    /// GET a JSON response from the given path.
    pub fn get_json(&self, path: &str) -> Result<serde_json::Value, String> {
        let url = format!("{}{}", self.base_url(), path);
        let mut resp = self
            .agent
            .get(&url)
            .call()
            .map_err(|e| format!("HTTP GET {} failed: {}", path, e))?;
        let json: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| format!("Failed to parse JSON from {}: {}", path, e))?;
        Ok(json)
    }

    /// GET a JSON response with query parameters.
    pub fn get_json_with_query(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<serde_json::Value, String> {
        let query: String = params
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("&");
        let url = if query.is_empty() {
            format!("{}{}", self.base_url(), path)
        } else {
            format!("{}{}?{}", self.base_url(), path, query)
        };
        let mut resp = self
            .agent
            .get(&url)
            .call()
            .map_err(|e| format!("HTTP GET {}?{} failed: {}", path, query, e))?;
        let json: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| format!("Failed to parse JSON: {}", e))?;
        Ok(json)
    }

    /// POST a JSON body and return the JSON response.
    pub fn post_json(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let url = format!("{}{}", self.base_url(), path);
        let mut resp = self
            .agent
            .post(&url)
            .send_json(body)
            .map_err(|e| format!("HTTP POST {} failed: {}", path, e))?;
        let json: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| format!("Failed to parse JSON from {}: {}", path, e))?;
        Ok(json)
    }

    /// Check whether the Core server is reachable.
    pub fn is_core_running(&self) -> bool {
        self.get_json("/v1/state").is_ok()
    }

    /// Open an SSE (Server-Sent Events) stream from the given path.
    ///
    /// Returns a boxed reader that yields SSE events. The caller is
    /// responsible for reading and parsing the event stream.
    ///
    pub fn get_sse(&self, path: &str) -> Result<Box<dyn Read + Send + Sync>, String> {
        let url = format!("{}{}", self.base_url(), path);
        let config = ureq::Agent::config_builder().timeout_global(None).build();
        let streaming_agent: ureq::Agent = config.into();
        let resp = streaming_agent
            .get(&url)
            .header("Accept", "text/event-stream")
            .call()
            .map_err(|e| format!("SSE connection to {} failed: {}", path, e))?;
        Ok(Box::new(resp.into_body().into_reader()))
    }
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
        assert_eq!(client.base_url(), "http://::1:7201");
    }

    #[test]
    fn base_url_custom_host_and_port() {
        let client = CoreClient::new("10.0.0.1", 9999);
        assert_eq!(client.base_url(), "http://10.0.0.1:9999");
    }
}
