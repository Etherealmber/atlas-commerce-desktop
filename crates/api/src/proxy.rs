//! Bounded HTTP proxy used by the local desktop WebView origin.
//!
//! The WebView keeps no bearer token. It calls this transparent request path
//! with a non-secret desktop marker or no authorization header; Rust injects
//! the vault-backed session and only returns the upstream response body.
//! Responses are buffered within the limit below; an event stream is refused
//! explicitly instead of waiting indefinitely.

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

fn streaming_unsupported_response() -> ProxyResponse {
    let body = serde_json::json!({
        "success": false,
        "code": "desktop_streaming_unsupported",
        "error": "Les réponses en flux ne sont pas prises en charge par le proxy bureau."
    });
    ProxyResponse {
        status: 501,
        headers: vec![(
            "content-type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        )],
        body: serde_json::to_vec(&body).unwrap_or_default(),
    }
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
        self.proxy_request_with_limit(request, MAX_PROXY_RESPONSE_BYTES)
            .await
    }

    async fn proxy_request_with_limit(
        &self,
        request: ProxyRequest<'_>,
        max_response_bytes: usize,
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
        let media_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
            });
        if media_type.as_deref() == Some("text/event-stream") {
            // Wry's custom-scheme response is one buffered body. Never wait
            // forever on an unending stream or silently corrupt it.
            return Ok(streaming_unsupported_response());
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_response_bytes as u64)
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
        if body.len() > max_response_bytes {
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
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve_once(
        status: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let status = status.to_owned();
        let content_type = content_type.to_owned();
        let job = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 4096];
            let mut header_end = None;
            let mut content_length = 0_usize;
            loop {
                let count = socket.read(&mut chunk).unwrap();
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..count]);
                if header_end.is_none()
                    && let Some(position) = bytes.windows(4).position(|part| part == b"\r\n\r\n")
                {
                    header_end = Some(position + 4);
                    let headers = String::from_utf8_lossy(&bytes[..position]).to_ascii_lowercase();
                    for line in headers.lines() {
                        if let Some(value) = line.strip_prefix("content-length:") {
                            content_length = value.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if header_end.is_some_and(|end| bytes.len() >= end + content_length) {
                    break;
                }
            }
            let headers = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(headers.as_bytes());
            let _ = socket.write_all(&body);
            String::from_utf8_lossy(&bytes).into_owned()
        });
        (format!("http://{address}"), job)
    }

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

    #[tokio::test]
    async fn proxy_injects_its_own_token_and_forwards_error_status_and_binary_bytes() {
        let token = format!("proxy-test-token-{}", std::process::id());
        let (url, server) = serve_once(
            "409 Conflict",
            "application/json",
            br#"{"success":false,"code":"STALE_REVISION","message":"retry"}"#.to_vec(),
        );
        let client = ApiClient::new(&url, "proxy-fingerprint", "atlas-proxy-test").unwrap();
        client.set_token(Some(token.clone()));
        let request = ProxyRequest {
            method: "PUT",
            path: "/api/products/7?source=desktop",
            headers: &[
                ("content-type".to_owned(), "application/json".to_owned()),
                (
                    "authorization".to_owned(),
                    "Bearer desktop-session-managed-by-rust".to_owned(),
                ),
            ],
            body: Some(br#"{"name":"test"}"#),
        };
        let response = client.proxy_request(request).await.unwrap();
        assert_eq!(response.status, 409);
        assert_eq!(
            response
                .headers
                .iter()
                .find(|(name, _)| name == "content-type")
                .map(|(_, value)| value.as_str()),
            Some("application/json")
        );
        assert!(String::from_utf8_lossy(&response.body).contains("STALE_REVISION"));
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("put /api/products/7?source=desktop "));
        assert!(request.contains(&format!(
            "authorization: bearer {}",
            token.to_ascii_lowercase()
        )));
        assert!(!request.contains("desktop-session-managed-by-rust"));
        assert!(request.contains("content-type: application/json"));
        assert!(request.contains(r#"{"name":"test"}"#));

        let binary = vec![0_u8, 1, 2, 0x7f, 0x80, 0xff, 0, 42];
        let (url, server) = serve_once("200 OK", "application/octet-stream", binary.clone());
        let client = ApiClient::new(&url, "proxy-fingerprint", "atlas-proxy-test").unwrap();
        let response = client
            .proxy_request(ProxyRequest {
                method: "GET",
                path: "/api/files/raw",
                headers: &[],
                body: None,
            })
            .await
            .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, binary);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn proxy_bounds_oversized_payloads_and_guards_streaming_without_buffering() {
        let client = ApiClient::new(
            "http://127.0.0.1:9",
            "proxy-fingerprint",
            "atlas-proxy-test",
        )
        .unwrap();
        let oversized = vec![b'x'; MAX_PROXY_REQUEST_BYTES + 1];
        let rejected = match client
            .proxy_request(ProxyRequest {
                method: "POST",
                path: "/api/upload",
                headers: &[],
                body: Some(&oversized),
            })
            .await
        {
            Err(error) => error,
            Ok(_) => panic!("oversized proxy request must be rejected"),
        };
        assert_eq!(rejected.status, 0);
        assert!(oversized.len() > MAX_PROXY_REQUEST_BYTES);

        let (url, server) = serve_once("200 OK", "application/json", b"0123456789".to_vec());
        let client = ApiClient::new(&url, "proxy-fingerprint", "atlas-proxy-test").unwrap();
        let too_large = client
            .proxy_request_with_limit(
                ProxyRequest {
                    method: "GET",
                    path: "/api/large",
                    headers: &[],
                    body: None,
                },
                8,
            )
            .await;
        assert!(too_large.is_err());
        server.join().unwrap();

        let (url, server) = serve_once(
            "200 OK",
            "text/event-stream; charset=utf-8",
            b"data: still-open\n\n".to_vec(),
        );
        let client = ApiClient::new(&url, "proxy-fingerprint", "atlas-proxy-test").unwrap();
        let response = client
            .proxy_request(ProxyRequest {
                method: "GET",
                path: "/api/events",
                headers: &[],
                body: None,
            })
            .await
            .unwrap();
        assert_eq!(response.status, 501);
        let body: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(body["code"], "desktop_streaming_unsupported");
        assert!(!String::from_utf8_lossy(&response.body).contains("still-open"));
        server.join().unwrap();
    }
}
