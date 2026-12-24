//! Bounded HTTP proxy used by the local desktop WebView origin.
//!
//! The WebView keeps no bearer token. It calls this transparent request path
//! with a non-secret desktop marker or no authorization header; Rust injects
//! the vault-backed session and only returns the upstream response body.

use crate::{ApiClient, ApiError};

/// Maximum request body accepted from the local WebView origin.
pub const MAX_PROXY_REQUEST_BYTES: usize = 32 * 1024 * 1024;
/// Maximum upstream response body buffered by the proxy.
pub const MAX_PROXY_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
/// Longest accepted API path and query.
pub const MAX_PROXY_PATH_BYTES: usize = 16 * 1024;

/// A bounded request captured from the local WebView origin.
pub struct ProxyRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub headers: &'a [(String, String)],
    pub body: Option<&'a [u8]>,
}

/// Raw upstream response returned by the proxy.
pub struct ProxyResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

const REQUEST_HEADER_ALLOWLIST: &[&str] = &[
    "accept",
    "accept-language",
    "content-type",
    "if-modified-since",
    "if-none-match",
    "range",
    "x-atlas-journal-context",
];

const RESPONSE_HEADER_ALLOWLIST: &[&str] = &[
    "cache-control",
    "content-disposition",
    "content-type",
    "etag",
    "last-modified",
    "retry-after",
    "x-atlas-demo-expires-at",
];

fn rejected(message: &'static str) -> ApiError {
    ApiError::transport(message)
}

fn valid_api_path(path: &str) -> bool {
    if path.len() > MAX_PROXY_PATH_BYTES
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let path_only = path.split('?').next().unwrap_or_default();
    path_only.starts_with("/api/")
        && !path_only.contains("..")
        && !path_only.contains("//")
        && !path_only.ends_with('/')
}

impl ApiClient {
    /// Forward one `/api/` request to the selected server. The caller-supplied
    /// authorization is deliberately ignored; only this client's session token
    /// can reach the upstream server. Returns HTTP error statuses as normal
    /// responses for the frontend's existing error handling.
    ///
    /// # Errors
    /// The method/path/body is outside the proxy policy, the upstream request
    /// fails at the transport layer, or the response exceeds the bound.
    pub async fn proxy_request(
        &self,
        request: ProxyRequest<'_>,
    ) -> Result<ProxyResponse, ApiError> {
        let method = match request.method.to_ascii_uppercase().as_str() {
            "GET" => reqwest::Method::GET,
            "HEAD" => reqwest::Method::HEAD,
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            "PATCH" => reqwest::Method::PATCH,
            "DELETE" => reqwest::Method::DELETE,
            _ => return Err(rejected("unsupported proxy method")),
        };
        if !valid_api_path(request.path) {
            return Err(rejected("invalid proxy path"));
        }
        let body = request.body.unwrap_or_default();
        if body.len() > MAX_PROXY_REQUEST_BYTES {
            return Err(rejected("proxy request body is too large"));
        }
        let mut builder = self.request(method, request.path);
        for (name, value) in request.headers {
            let lower = name.to_ascii_lowercase();
            if !REQUEST_HEADER_ALLOWLIST.contains(&lower.as_str())
                || value.len() > 4096
                || value.chars().any(|character| character.is_control())
            {
                continue;
            }
            builder = builder.header(lower, value);
        }
        if !body.is_empty() {
            builder = builder.body(body.to_vec());
        }
        let response = builder
            .send()
            .await
            .map_err(|_| rejected("proxy transport failed"))?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_PROXY_RESPONSE_BYTES as u64)
        {
            return Err(rejected("proxy response body is too large"));
        }
        let status = response.status().as_u16();
        let mut headers = Vec::new();
        for name in RESPONSE_HEADER_ALLOWLIST {
            if let Some(value) = response.headers().get(*name)
                && let Ok(value) = value.to_str()
                && value.len() <= 4096
                && !value.chars().any(char::is_control)
            {
                headers.push(((*name).to_owned(), value.to_owned()));
            }
        }
        let body = response
            .bytes()
            .await
            .map_err(|_| rejected("proxy response body failed"))?
            .to_vec();
        if body.len() > MAX_PROXY_RESPONSE_BYTES {
            return Err(rejected("proxy response body is too large"));
        }
        Ok(ProxyResponse {
            status,
            headers,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_paths_are_strictly_scoped_to_api_and_not_absolute_urls() {
        for path in [
            "/api/auth/me",
            "/api/products?limit=20",
            "/api/reports/export?format=pdf",
        ] {
            assert!(valid_api_path(path), "{path}");
        }
        for path in [
            "",
            "/api",
            "/api/",
            "/api/../admin",
            "/api//evil",
            "https://evil.example/api/auth/me",
            "/api\\evil",
            "/other",
            "/api/auth/me\r\nX-Evil: yes",
        ] {
            assert!(!valid_api_path(path), "{path}");
        }
    }
}
