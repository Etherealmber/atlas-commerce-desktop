//! Stateful typed bridge behind the local WebView IPC endpoint.
//!
//! This module owns login/OTP/logout and the session projection. It never
//! returns a token to JavaScript. Production implementations persist sessions
//! only in the OS vault; the generic `LocalStore` is not involved.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use atlas_api::ApiClient;
use atlas_core::SessionRecord;
use atlas_core::desktop_ipc_contract::{Capabilities, ErrorCode, Request, Response, SessionState};
use atlas_core::vault::{self, VaultError};
use zeroize::Zeroizing;

/// Persistent session storage used by the bridge. Production uses the OS
/// credential vault; tests can provide a memory implementation.
pub trait SessionVault: Send + Sync {
    fn load(&self, server: &str) -> Result<Option<SessionRecord>, VaultError>;
    fn save(&self, session: &SessionRecord) -> Result<(), VaultError>;
    fn remove(&self, session: &SessionRecord) -> Result<(), VaultError>;
}

/// Production vault adapter. It mirrors the existing desktop session contract:
/// OS vault only, no token on disk, no fallback to plaintext.
#[derive(Debug, Default)]
pub struct OsVault;

impl SessionVault for OsVault {
    fn load(&self, server: &str) -> Result<Option<SessionRecord>, VaultError> {
        vault::load(server)
    }

    fn save(&self, session: &SessionRecord) -> Result<(), VaultError> {
        vault::save(session)
    }

    fn remove(&self, session: &SessionRecord) -> Result<(), VaultError> {
        vault::remove(session)
    }
}

struct PendingLogin {
    username: String,
    password: Zeroizing<String>,
}

/// JSON body accepted by the local custom-scheme API proxy endpoint. The
/// frontend adapter sends only a method, relative `/api/...` path, selected
/// headers and an optional UTF-8 body. Any supplied Authorization header is
/// ignored by Rust and never forwarded.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiProxyRequest {
    pub path: String,
    pub method: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
}

/// Internal normalized proxy request used by both the JSON endpoint and the
/// direct same-origin `/api/*` custom-scheme route.
#[derive(Debug)]
pub struct ApiProxyCall {
    pub path: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl ApiProxyRequest {
    #[must_use]
    pub fn into_call(self) -> ApiProxyCall {
        ApiProxyCall {
            path: self.path,
            method: self.method,
            headers: self.headers.into_iter().collect(),
            body: self.body.map(String::into_bytes),
        }
    }
}

/// Raw HTTP result returned to the Wry response adapter.
#[derive(Debug)]
pub struct ApiProxyReply {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl ApiProxyReply {
    fn error(status: u16, code: &'static str) -> Self {
        let body = serde_json::json!({
            "success": false,
            "code": code,
            "error": "Service indisponible."
        });
        let bytes = serde_json::to_vec(&body).unwrap_or_default();
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_owned(), "application/json".to_owned());
        Self {
            status,
            headers,
            body: bytes,
        }
    }
}

pub struct DesktopBridge {
    server_url: String,
    fingerprint: String,
    client: ApiClient,
    vault: Arc<dyn SessionVault>,
    session: RwLock<Option<SessionRecord>>,
    pending_otp: Mutex<Option<PendingLogin>>,
}

impl DesktopBridge {
    /// Create the production bridge against the selected HTTPS server and
    /// device fingerprint, restoring an existing OS-vault session if present.
    ///
    /// # Errors
    /// The HTTP client could not be constructed.
    pub fn new(server_url: &str, fingerprint: &str) -> Result<Self, &'static str> {
        Self::with_vault(server_url, fingerprint, Arc::new(OsVault))
    }

    /// Testable constructor with a caller-supplied session vault.
    ///
    /// # Errors
    /// The HTTP client could not be constructed.
    pub fn with_vault(
        server_url: &str,
        fingerprint: &str,
        vault: Arc<dyn SessionVault>,
    ) -> Result<Self, &'static str> {
        let server_url = server_url.trim_end_matches('/').to_owned();
        let client = ApiClient::new(
            &server_url,
            fingerprint,
            concat!("atlas-commerce-desktop/", env!("CARGO_PKG_VERSION")),
        )
        .map_err(|_| "HTTP client unavailable")?;
        let bridge = Self {
            server_url: server_url.clone(),
            fingerprint: fingerprint.to_owned(),
            client,
            vault,
            session: RwLock::new(None),
            pending_otp: Mutex::new(None),
        };
        if let Ok(Some(session)) = bridge.vault.load(&server_url)
            && session.server_url == server_url
            && !session.token.is_empty()
            && !session.username.trim().is_empty()
        {
            bridge.client.set_token(Some(session.token.clone()));
            *bridge
                .session
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session);
        }
        Ok(bridge)
    }

    #[must_use]
    pub fn server_url(&self) -> &str {
        &self.server_url
    }

    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn session_state(&self) -> SessionState {
        let session = self
            .session
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match session.as_ref() {
            None => SessionState::Anonymous,
            Some(session) => SessionState::Authenticated {
                username: session.username.clone(),
                role: session.role.clone(),
                display_name: session.display_name.clone(),
                server_url: session.server_url.clone(),
            },
        }
    }

    /// Dispatch one already-validated typed request. Never panics on backend
    /// errors and never returns a token or raw backend message.
    pub async fn handle(&self, request: Request) -> Response {
        let id = request.id();
        match request {
            Request::GetCapabilities { .. } => Response::capabilities(id, Capabilities::wired()),
            Request::GetSessionStatus { .. } => Response::ok(id, Some(self.session_state())),
            Request::Login {
                username, password, ..
            } => {
                let username = username.trim().to_owned();
                match self.client.login(&username, &password).await {
                    Ok(response) => self.finish_login(id, response, username, Some(password)),
                    Err(error) => Response::error(id, map_api_error(&error)),
                }
            }
            Request::VerifyOtp { code, .. } => {
                let pending = self
                    .pending_otp
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                let Some(pending) = pending else {
                    return Response::error(id, ErrorCode::InvalidOtp);
                };
                match self
                    .client
                    .verify_otp(&pending.username, &pending.password, code.trim())
                    .await
                {
                    Ok(response) => {
                        let username = pending.username.clone();
                        let password = pending.password.to_string();
                        let response = self.finish_login(id, response, username, Some(password));
                        if response.status
                            == atlas_core::desktop_ipc_contract::ResponseStatus::Error
                            && response.error == Some(ErrorCode::InvalidOtp)
                        {
                            *self
                                .pending_otp
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pending);
                        }
                        response
                    }
                    Err(error) => {
                        if matches!(error.code.as_deref(), Some("BAD_OTP" | "OTP_EXPIRED")) {
                            *self
                                .pending_otp
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pending);
                        }
                        Response::error(id, map_api_error(&error))
                    }
                }
            }
            Request::Logout { .. } => {
                // Revoke the server session when online. Local sign-out is
                // still completed if the server is unreachable.
                let _ = self.client.logout().await;
                let session = self
                    .session
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if let Some(session) = session
                    && self.vault.remove(&session).is_err()
                {
                    return Response::error(id, ErrorCode::VaultUnavailable);
                }
                *self
                    .session
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                *self
                    .pending_otp
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                self.client.set_token(None);
                Response::ok(id, Some(SessionState::Anonymous))
            }
        }
    }

    /// Token-free projection used by the host only to seed the page's
    /// synchronous desktop-session flag before the frontend bundle starts.
    #[must_use]
    pub fn session_projection(&self) -> SessionState {
        self.session_state()
    }

    /// Forward an authenticated same-origin API request. The JS-supplied
    /// Authorization header is never part of [`ApiProxyCall`]; the Rust client
    /// injects the vault-backed bearer token. Credential/token-issuing auth
    /// endpoints are only reachable through the typed login/OTP bridge.
    pub async fn api_proxy(&self, call: ApiProxyCall) -> ApiProxyReply {
        let path_only = call.path.split('?').next().unwrap_or_default();
        let normalized = path_only.trim_end_matches('/').to_ascii_lowercase();
        if matches!(
            normalized.as_str(),
            "/api/auth/login"
                | "/api/auth/verify-otp"
                | "/api/auth/verify-link"
                | "/api/auth/role-refresh"
                | "/api/auth/webauthn/login/verify"
                | "/api/auth/webauthn/register/verify"
                | "/api/demo/start"
        ) {
            return ApiProxyReply::error(403, "desktop_bridge_required");
        }
        let request = atlas_api::proxy::ProxyRequest {
            method: &call.method,
            path: &call.path,
            headers: &call.headers,
            body: call.body.as_deref(),
        };
        let Ok(mut response) = self.client.proxy_request(request).await else {
            return ApiProxyReply::error(502, "desktop_proxy_unavailable");
        };
        let headers: BTreeMap<String, String> = response.headers.drain(..).collect();
        if headers
            .get("content-type")
            .is_some_and(|value| is_json_media_type(value))
            && let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&response.body)
        {
            strip_token_fields(&mut value);
            if let Ok(bytes) = serde_json::to_vec(&value) {
                response.body = bytes;
            }
        }
        ApiProxyReply {
            status: response.status,
            headers,
            body: response.body,
        }
    }

    fn finish_login(
        &self,
        id: u64,
        response: atlas_api::LoginResponse,
        username_fallback: String,
        password: Option<String>,
    ) -> Response {
        if response.needs_otp {
            if let Some(password) = password {
                *self
                    .pending_otp
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(PendingLogin {
                    username: username_fallback,
                    password: Zeroizing::new(password),
                });
            }
            return Response::error(id, ErrorCode::OtpRequired);
        }
        if !response.success {
            return Response::error(id, ErrorCode::InvalidCredentials);
        }
        let Some(token) = response.token.filter(|token| !token.is_empty()) else {
            return Response::error(id, ErrorCode::Internal);
        };
        let session = SessionRecord {
            server_url: self.server_url.clone(),
            username: response.username.unwrap_or(username_fallback),
            role: response.role.unwrap_or_else(|| "user".to_owned()),
            display_name: response.display_name.unwrap_or_default(),
            email: String::new(),
            avatar_url: String::new(),
            token,
        };
        if self.vault.save(&session).is_err() {
            self.client.set_token(None);
            return Response::error(id, ErrorCode::VaultUnavailable);
        }
        self.client.set_token(Some(session.token.clone()));
        let state = SessionState::Authenticated {
            username: session.username.clone(),
            role: session.role.clone(),
            display_name: session.display_name.clone(),
            server_url: session.server_url.clone(),
        };
        *self
            .session
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session);
        *self
            .pending_otp
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        Response::ok(id, Some(state))
    }
}

fn is_json_media_type(value: &str) -> bool {
    let media_type = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media_type.ends_with("/json") || media_type.ends_with("+json")
}

fn strip_token_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            object.remove("token");
            object.remove("access_token");
            object.remove("refresh_token");
            for nested in object.values_mut() {
                strip_token_fields(nested);
            }
        }
        serde_json::Value::Array(items) => {
            for nested in items {
                strip_token_fields(nested);
            }
        }
        _ => {}
    }
}

fn map_api_error(error: &atlas_api::ApiError) -> ErrorCode {
    match error.code.as_deref() {
        Some("BAD_PASSWORD" | "PASSWORD_REQUIRED") => ErrorCode::InvalidCredentials,
        Some("BAD_OTP" | "OTP_EXPIRED" | "OTP_NOT_REQUESTED") => ErrorCode::InvalidOtp,
        Some("OTP_REQUIRED") => ErrorCode::OtpRequired,
        Some("RATE_LIMITED") => ErrorCode::RateLimited,
        _ if error.status == 429 => ErrorCode::RateLimited,
        _ if error.status == 401 => ErrorCode::InvalidCredentials,
        _ if error.status == 0 => ErrorCode::Transport,
        _ => ErrorCode::Internal,
    }
}

struct IpcJob {
    request: Request,
    reply: Box<dyn FnOnce(Response) + Send + 'static>,
    cancel: tokio::sync::watch::Receiver<bool>,
}

/// Async worker used by the WebView custom-scheme handler. Dispatching only
/// enqueues work; no HTTP request or vault operation runs on the UI loop.
#[derive(Clone)]
pub struct IpcDispatcher {
    sender: tokio::sync::mpsc::UnboundedSender<IpcJob>,
    shutdown: Arc<tokio::sync::watch::Sender<bool>>,
}

impl IpcDispatcher {
    /// Start one named worker thread with a current-thread Tokio runtime. Each
    /// request runs as its own task so slow login/OTP calls do not delay
    /// capabilities or session-status reads on the same bridge.
    #[must_use]
    pub fn spawn(bridge: Arc<DesktopBridge>, timeout: Duration) -> Self {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<IpcJob>();
        let (shutdown, _) = tokio::sync::watch::channel(false);
        let shutdown = Arc::new(shutdown);
        let _ = std::thread::Builder::new()
            .name("atlas-ipc-worker".to_owned())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    while let Some(job) = receiver.recv().await {
                        let bridge = Arc::clone(&bridge);
                        let id = job.request.id();
                        tokio::spawn(async move {
                            let response = tokio::select! {
                                result = tokio::time::timeout(timeout, bridge.handle(job.request)) => {
                                    result.unwrap_or_else(|_| Response::error(id, ErrorCode::Timeout))
                                }
                                _ = cancelled(job.cancel) => Response::error(id, ErrorCode::Cancelled),
                            };
                            (job.reply)(response);
                        });
                    }
                });
            });
        Self { sender, shutdown }
    }

    /// Enqueue one typed request. The reply callback runs exactly once on the
    /// worker thread, or immediately with `internal` if the worker is gone.
    pub fn dispatch<F>(&self, request: Request, reply: F)
    where
        F: FnOnce(Response) + Send + 'static,
    {
        let id = request.id();
        let job = IpcJob {
            request,
            reply: Box::new(reply),
            cancel: self.shutdown.subscribe(),
        };
        if let Err(error) = self.sender.send(job) {
            let job = error.0;
            (job.reply)(Response::error(id, ErrorCode::Internal));
        }
    }

    /// Cancel all in-flight requests. Used when the WebView shell closes.
    pub fn shutdown(&self) {
        let _ = self.shutdown.send(true);
    }
}

struct ApiProxyJob {
    call: ApiProxyCall,
    reply: Box<dyn FnOnce(ApiProxyReply) + Send + 'static>,
    cancel: tokio::sync::watch::Receiver<bool>,
}

/// Async worker for the Rust-managed API proxy. It shares the same bridge
/// instance as [`IpcDispatcher`] but uses its own task per request, so a slow
/// resource fetch cannot block login/OTP/logout IPC or vice versa.
#[derive(Clone)]
pub struct ApiProxyDispatcher {
    sender: tokio::sync::mpsc::UnboundedSender<ApiProxyJob>,
    shutdown: Arc<tokio::sync::watch::Sender<bool>>,
}

impl ApiProxyDispatcher {
    /// Start the proxy worker with the same bounded timeout as IPC requests.
    #[must_use]
    pub fn spawn(bridge: Arc<DesktopBridge>, timeout: Duration) -> Self {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<ApiProxyJob>();
        let (shutdown, _) = tokio::sync::watch::channel(false);
        let shutdown = Arc::new(shutdown);
        let _ = std::thread::Builder::new()
            .name("atlas-api-proxy-worker".to_owned())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    while let Some(job) = receiver.recv().await {
                        let bridge = Arc::clone(&bridge);
                        tokio::spawn(async move {
                            let reply = tokio::select! {
                                result = tokio::time::timeout(timeout, bridge.api_proxy(job.call)) => {
                                    result.unwrap_or_else(|_| ApiProxyReply::error(504, "desktop_proxy_timeout"))
                                }
                                _ = cancelled(job.cancel) => ApiProxyReply::error(503, "desktop_proxy_cancelled"),
                            };
                            (job.reply)(reply);
                        });
                    }
                });
            });
        Self { sender, shutdown }
    }

    /// Enqueue one already-parsed proxy call. On a dead worker the callback is
    /// invoked synchronously with a typed error envelope.
    pub fn dispatch<F>(&self, call: ApiProxyCall, reply: F)
    where
        F: FnOnce(ApiProxyReply) + Send + 'static,
    {
        let job = ApiProxyJob {
            call,
            reply: Box::new(reply),
            cancel: self.shutdown.subscribe(),
        };
        if let Err(error) = self.sender.send(job) {
            let job = error.0;
            (job.reply)(ApiProxyReply::error(503, "desktop_proxy_unavailable"));
        }
    }

    /// Cancel all in-flight proxy requests when the shell closes.
    pub fn shutdown(&self) {
        let _ = self.shutdown.send(true);
    }
}

async fn cancelled(mut receiver: tokio::sync::watch::Receiver<bool>) {
    if *receiver.borrow() {
        return;
    }
    let _ = receiver.changed().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_core::desktop_ipc_contract::{PROTOCOL_VERSION, ResponseStatus};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[derive(Default)]
    struct MemoryVault(Mutex<Option<SessionRecord>>);

    impl SessionVault for MemoryVault {
        fn load(&self, _server: &str) -> Result<Option<SessionRecord>, VaultError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, session: &SessionRecord) -> Result<(), VaultError> {
            *self.0.lock().unwrap() = Some(session.clone());
            Ok(())
        }
        fn remove(&self, _session: &SessionRecord) -> Result<(), VaultError> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    fn serve_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let status = status.to_owned();
        let body = body.to_owned();
        let job = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 2048];
            loop {
                let count = socket.read(&mut chunk).unwrap();
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..count]);
                if bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&bytes).into_owned()
        });
        (format!("http://{address}"), job)
    }

    fn serve_blocked_login(
        body: String,
    ) -> (
        String,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
        std::thread::JoinHandle<String>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let job = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 2048];
            loop {
                let count = socket.read(&mut chunk).unwrap();
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..count]);
                if bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes());
            String::from_utf8_lossy(&bytes).into_owned()
        });
        (format!("http://{address}"), arrived_rx, release_tx, job)
    }

    fn login_body() -> String {
        r#"{"success":true,"needs_otp":false,"token":"fictional-session-token","username":"owner","role":"owner","display_name":"Owner"}"#.to_owned()
    }

    fn read_http_request(socket: &mut std::net::TcpStream) -> String {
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
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn serve_otp_flow(
        username: String,
        password: String,
        otp: String,
        token: String,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let job = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for step in 0..3 {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_http_request(&mut socket);
                let (headers, body) = request.split_once("\r\n\r\n").unwrap();
                let normalized = headers.to_ascii_lowercase();
                let response = if step == 2 {
                    if !normalized.starts_with("get /api/auth/me ") {
                        panic!("expected authenticated API proxy request");
                    }
                    let expected_authorization = format!("authorization: bearer {token}");
                    if !normalized
                        .lines()
                        .any(|line| line == expected_authorization)
                    {
                        panic!("proxy did not inject the real session token");
                    }
                    if normalized.contains("desktop-session-managed-by-rust") {
                        panic!("frontend marker reached the upstream server");
                    }
                    format!(
                        r#"{{"success":true,"data":{{"username":"{username}","role":"owner"}},"token":"must-not-cross"}}"#
                    )
                } else if step == 0 {
                    let payload: serde_json::Value = serde_json::from_str(body).unwrap();
                    if !normalized.starts_with("post /api/auth/login ") {
                        panic!("expected login endpoint");
                    }
                    if payload["username"] != username || payload["password"] != password {
                        panic!("login mock received unexpected credentials");
                    }
                    r#"{"success":false,"needs_otp":true}"#.to_owned()
                } else {
                    let payload: serde_json::Value = serde_json::from_str(body).unwrap();
                    if !normalized.starts_with("post /api/auth/verify-otp ") {
                        panic!("expected OTP verification endpoint");
                    }
                    if payload["username"] != username
                        || payload["password"] != password
                        || payload["otp"] != otp
                    {
                        panic!("OTP mock received unexpected credentials");
                    }
                    format!(
                        r#"{{"success":true,"needs_otp":false,"token":"{token}","username":"{username}","role":"owner","display_name":"Owner"}}"#
                    )
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                socket.write_all(reply.as_bytes()).unwrap();
                requests.push(request);
            }
            requests
        });
        (format!("http://{address}"), job)
    }

    #[test]
    fn slow_login_does_not_block_capabilities_or_session_status() {
        let (url, arrived, release, server) = serve_blocked_login(login_body());
        let bridge = Arc::new(
            DesktopBridge::with_vault(
                &url,
                "fixture-fingerprint",
                Arc::new(MemoryVault::default()),
            )
            .unwrap(),
        );
        let dispatcher = IpcDispatcher::spawn(bridge, Duration::from_secs(3));
        let (login_tx, login_rx) = std::sync::mpsc::channel();
        let login_password = format!("slow-login-password-{}", std::process::id());
        dispatcher.dispatch(
            Request::Login {
                version: PROTOCOL_VERSION,
                id: 100,
                username: "owner".into(),
                password: login_password,
            },
            move |response| {
                let _ = login_tx.send(response);
            },
        );
        arrived
            .recv_timeout(Duration::from_secs(2))
            .expect("login request did not reach the blocked server");

        let (capabilities_tx, capabilities_rx) = std::sync::mpsc::channel();
        dispatcher.dispatch(
            Request::GetCapabilities {
                version: PROTOCOL_VERSION,
                id: 101,
            },
            move |response| {
                let _ = capabilities_tx.send(response);
            },
        );
        let capabilities = capabilities_rx
            .recv_timeout(Duration::from_millis(750))
            .expect("get_capabilities was blocked by the slow login");
        assert_eq!(capabilities.status, ResponseStatus::Ok);

        let (status_tx, status_rx) = std::sync::mpsc::channel();
        dispatcher.dispatch(
            Request::GetSessionStatus {
                version: PROTOCOL_VERSION,
                id: 102,
            },
            move |response| {
                let _ = status_tx.send(response);
            },
        );
        let status = status_rx
            .recv_timeout(Duration::from_millis(750))
            .expect("get_session_status was blocked by the slow login");
        assert_eq!(status.status, ResponseStatus::Ok);
        assert_eq!(status.session, Some(SessionState::Anonymous));
        assert!(login_rx.try_recv().is_err(), "login completed too early");

        release.send(()).unwrap();
        let login = login_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("login did not finish after server release");
        assert_eq!(login.status, ResponseStatus::Ok);
        server.join().unwrap();
    }

    #[test]
    fn slow_login_times_out_without_blocking_and_maps_explicitly() {
        let (url, arrived, release, server) = serve_blocked_login(login_body());
        let bridge = Arc::new(
            DesktopBridge::with_vault(
                &url,
                "fixture-fingerprint",
                Arc::new(MemoryVault::default()),
            )
            .unwrap(),
        );
        let dispatcher = IpcDispatcher::spawn(bridge, Duration::from_millis(150));
        let (login_tx, login_rx) = std::sync::mpsc::channel();
        dispatcher.dispatch(
            Request::Login {
                version: PROTOCOL_VERSION,
                id: 200,
                username: "owner".into(),
                password: format!("timeout-password-{}", std::process::id()),
            },
            move |response| {
                let _ = login_tx.send(response);
            },
        );
        arrived
            .recv_timeout(Duration::from_secs(2))
            .expect("blocked server did not receive request");
        let response = login_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("timeout response was not delivered");
        assert_eq!(response.status, ResponseStatus::Error);
        assert_eq!(response.error, Some(ErrorCode::Timeout));

        let (caps_tx, caps_rx) = std::sync::mpsc::channel();
        dispatcher.dispatch(
            Request::GetCapabilities {
                version: PROTOCOL_VERSION,
                id: 201,
            },
            move |response| {
                let _ = caps_tx.send(response);
            },
        );
        let caps = caps_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("worker did not stay responsive after timeout");
        assert_eq!(caps.status, ResponseStatus::Ok);
        let _ = release.send(());
        server.join().unwrap();
    }

    #[test]
    fn shutdown_cancels_in_flight_login_with_cancelled_code() {
        let (url, arrived, release, server) = serve_blocked_login(login_body());
        let bridge = Arc::new(
            DesktopBridge::with_vault(
                &url,
                "fixture-fingerprint",
                Arc::new(MemoryVault::default()),
            )
            .unwrap(),
        );
        let dispatcher = IpcDispatcher::spawn(bridge, Duration::from_secs(5));
        let (login_tx, login_rx) = std::sync::mpsc::channel();
        dispatcher.dispatch(
            Request::Login {
                version: PROTOCOL_VERSION,
                id: 300,
                username: "owner".into(),
                password: format!("cancel-password-{}", std::process::id()),
            },
            move |response| {
                let _ = login_tx.send(response);
            },
        );
        arrived
            .recv_timeout(Duration::from_secs(2))
            .expect("blocked server did not receive request");
        dispatcher.shutdown();
        let response = login_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("cancellation response was not delivered");
        assert_eq!(response.status, ResponseStatus::Error);
        assert_eq!(response.error, Some(ErrorCode::Cancelled));
        let _ = release.send(());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn login_session_status_logout_round_trip_over_typed_bridge() {
        let (url, server) = serve_once(
            "200 OK",
            r#"{"success":true,"needs_otp":false,"token":"fictional-session-token","username":"owner","role":"owner","display_name":"Owner"}"#,
        );
        let vault = Arc::new(MemoryVault::default());
        let bridge = DesktopBridge::with_vault(&url, "fixture-fingerprint", vault.clone()).unwrap();
        let capabilities = bridge
            .handle(Request::GetCapabilities {
                version: PROTOCOL_VERSION,
                id: 1,
            })
            .await;
        assert_eq!(capabilities.status, ResponseStatus::Ok);
        assert_eq!(capabilities.capabilities, Some(Capabilities::wired()));
        let login_password = format!("fixture-password-{}", std::process::id());
        let login = bridge
            .handle(Request::Login {
                version: PROTOCOL_VERSION,
                id: 2,
                username: "owner".into(),
                password: login_password.clone(),
            })
            .await;
        assert_eq!(login.status, ResponseStatus::Ok);
        assert_eq!(
            login.session,
            Some(SessionState::Authenticated {
                username: "owner".into(),
                role: "owner".into(),
                display_name: "Owner".into(),
                server_url: url.clone(),
            })
        );
        let json = String::from_utf8(login.to_json().unwrap()).unwrap();
        assert!(!json.contains("fictional-session-token"));
        assert!(!json.contains(&login_password));
        assert_eq!(
            vault
                .0
                .lock()
                .unwrap()
                .as_ref()
                .map(|session| session.token.as_str()),
            Some("fictional-session-token")
        );
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /api/auth/login HTTP/1.1"),
            "{request}"
        );
        let status = bridge
            .handle(Request::GetSessionStatus {
                version: PROTOCOL_VERSION,
                id: 3,
            })
            .await;
        assert_eq!(status.status, ResponseStatus::Ok);
        assert!(matches!(
            status.session,
            Some(SessionState::Authenticated { .. })
        ));
        let logout = bridge
            .handle(Request::Logout {
                version: PROTOCOL_VERSION,
                id: 4,
            })
            .await;
        assert_eq!(logout.status, ResponseStatus::Ok);
        assert_eq!(logout.session, Some(SessionState::Anonymous));
        assert!(vault.0.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn backend_failures_map_to_allowlisted_errors() {
        let (url, server) = serve_once(
            "401 Unauthorized",
            r#"{"success":false,"error":"Identifiants incorrects.","code":"BAD_PASSWORD"}"#,
        );
        let vault = Arc::new(MemoryVault::default());
        let bridge = DesktopBridge::with_vault(&url, "fixture-fingerprint", vault).unwrap();
        let wrong_password = format!("wrong-password-{}", std::process::id());
        let response = bridge
            .handle(Request::Login {
                version: PROTOCOL_VERSION,
                id: 5,
                username: "owner".into(),
                password: wrong_password,
            })
            .await;
        assert_eq!(response.status, ResponseStatus::Error);
        assert_eq!(response.error, Some(ErrorCode::InvalidCredentials));
        let json = String::from_utf8(response.to_json().unwrap()).unwrap();
        assert!(!json.contains("Identifiants"));
        server.join().unwrap();
        let no_pending = bridge
            .handle(Request::VerifyOtp {
                version: PROTOCOL_VERSION,
                id: 6,
                code: "123456".into(),
            })
            .await;
        assert_eq!(no_pending.error, Some(ErrorCode::InvalidOtp));
    }

    #[tokio::test]
    async fn otp_round_trip_stores_only_the_vault_session_and_logout_clears_it() {
        let username = format!("otp-owner-{}", std::process::id());
        let password = format!("runtime-otp-password-{}", std::process::id());
        let otp = format!("{:06}", 200_000 + (std::process::id() % 700_000));
        let token = format!("runtime-session-token-{}", std::process::id());
        let (url, server) = serve_otp_flow(
            username.clone(),
            password.clone(),
            otp.clone(),
            token.clone(),
        );
        let vault = Arc::new(MemoryVault::default());
        let bridge = DesktopBridge::with_vault(&url, "fixture-fingerprint", vault.clone()).unwrap();

        let capabilities = bridge
            .handle(Request::GetCapabilities {
                version: PROTOCOL_VERSION,
                id: 10,
            })
            .await;
        assert_eq!(capabilities.status, ResponseStatus::Ok);
        assert_eq!(capabilities.capabilities, Some(Capabilities::wired()));
        assert!(vault.0.lock().unwrap().is_none());

        let login = bridge
            .handle(Request::Login {
                version: PROTOCOL_VERSION,
                id: 11,
                username: username.clone(),
                password: password.clone(),
            })
            .await;
        assert_eq!(login.status, ResponseStatus::Error);
        assert_eq!(login.error, Some(ErrorCode::OtpRequired));
        assert!(login.session.is_none());
        let login_json = String::from_utf8(login.to_json().unwrap()).unwrap();
        assert!(!login_json.contains(&password));
        assert!(!login_json.contains("token"));
        assert!(vault.0.lock().unwrap().is_none());

        let verify = bridge
            .handle(Request::VerifyOtp {
                version: PROTOCOL_VERSION,
                id: 12,
                code: otp.clone(),
            })
            .await;
        assert_eq!(verify.status, ResponseStatus::Ok);
        assert_eq!(
            verify.session,
            Some(SessionState::Authenticated {
                username: username.clone(),
                role: "owner".into(),
                display_name: "Owner".into(),
                server_url: url.clone(),
            })
        );
        let verify_json = String::from_utf8(verify.to_json().unwrap()).unwrap();
        assert!(!verify_json.contains(&token));
        assert!(!verify_json.contains(&password));
        assert!(!verify_json.contains(&otp));
        assert!(!verify_json.contains("token"));
        assert_eq!(
            vault
                .0
                .lock()
                .unwrap()
                .as_ref()
                .map(|session| session.token.as_str()),
            Some(token.as_str())
        );

        let status = bridge
            .handle(Request::GetSessionStatus {
                version: PROTOCOL_VERSION,
                id: 13,
            })
            .await;
        assert_eq!(status.status, ResponseStatus::Ok);
        assert!(matches!(
            status.session,
            Some(SessionState::Authenticated { .. })
        ));

        let proxied = bridge
            .api_proxy(ApiProxyCall {
                path: "/api/auth/me".into(),
                method: "GET".into(),
                headers: vec![(
                    "Authorization".into(),
                    "Bearer desktop-session-managed-by-rust".into(),
                )],
                body: None,
            })
            .await;
        assert_eq!(proxied.status, 200);
        let proxy_body = String::from_utf8(proxied.body).unwrap();
        assert!(proxy_body.contains(&username));
        assert!(proxy_body.contains("\"role\":\"owner\""));
        assert!(!proxy_body.contains("must-not-cross"));
        assert_eq!(
            proxied.headers.get("content-type").map(String::as_str),
            Some("application/json")
        );
        let blocked = bridge
            .api_proxy(ApiProxyCall {
                path: "/api/auth/login".into(),
                method: "POST".into(),
                headers: vec![],
                body: Some(br#"{"username":"owner","password":"must-not-cross"}"#.to_vec()),
            })
            .await;
        assert_eq!(blocked.status, 403);
        let blocked_body = String::from_utf8(blocked.body).unwrap();
        assert!(blocked_body.contains("desktop_bridge_required"));
        assert!(!blocked_body.contains("must-not-cross"));

        let logout = bridge
            .handle(Request::Logout {
                version: PROTOCOL_VERSION,
                id: 14,
            })
            .await;
        assert_eq!(logout.status, ResponseStatus::Ok);
        assert_eq!(logout.session, Some(SessionState::Anonymous));
        assert!(vault.0.lock().unwrap().is_none());
        let after = bridge
            .handle(Request::GetSessionStatus {
                version: PROTOCOL_VERSION,
                id: 15,
            })
            .await;
        assert_eq!(after.session, Some(SessionState::Anonymous));
        let retry_otp = bridge
            .handle(Request::VerifyOtp {
                version: PROTOCOL_VERSION,
                id: 16,
                code: otp,
            })
            .await;
        assert_eq!(retry_otp.error, Some(ErrorCode::InvalidOtp));

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[0].starts_with("POST /api/auth/login "));
        assert!(requests[1].starts_with("POST /api/auth/verify-otp "));
        assert!(requests[2].starts_with("GET /api/auth/me "));
    }
}
