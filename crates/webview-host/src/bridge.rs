//! Stateful typed bridge behind the local WebView IPC endpoint.
//!
//! This module owns login/OTP/logout and the session projection. It never
//! returns a token to JavaScript. Production implementations persist sessions
//! only in the OS vault; the generic `LocalStore` is not involved.

use std::sync::Arc;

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

pub struct DesktopBridge {
    server_url: String,
    fingerprint: String,
    client: ApiClient,
    vault: Arc<dyn SessionVault>,
    session: Option<SessionRecord>,
    pending_otp: Option<PendingLogin>,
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
        let mut bridge = Self {
            server_url: server_url.clone(),
            fingerprint: fingerprint.to_owned(),
            client,
            vault,
            session: None,
            pending_otp: None,
        };
        if let Ok(Some(session)) = bridge.vault.load(&server_url)
            && session.server_url == server_url
            && !session.token.is_empty()
            && !session.username.trim().is_empty()
        {
            bridge.client.set_token(Some(session.token.clone()));
            bridge.session = Some(session);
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
        match &self.session {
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
    pub async fn handle(&mut self, request: Request) -> Response {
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
                let Some(pending) = self.pending_otp.take() else {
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
                            self.pending_otp = Some(pending);
                        }
                        response
                    }
                    Err(error) => {
                        if matches!(error.code.as_deref(), Some("BAD_OTP" | "OTP_EXPIRED")) {
                            self.pending_otp = Some(pending);
                        }
                        Response::error(id, map_api_error(&error))
                    }
                }
            }
            Request::Logout { .. } => {
                if let Some(session) = self.session.clone()
                    && self.vault.remove(&session).is_err()
                {
                    return Response::error(id, ErrorCode::VaultUnavailable);
                }
                self.session = None;
                self.pending_otp = None;
                self.client.set_token(None);
                Response::ok(id, Some(SessionState::Anonymous))
            }
        }
    }

    fn finish_login(
        &mut self,
        id: u64,
        response: atlas_api::LoginResponse,
        username_fallback: String,
        password: Option<String>,
    ) -> Response {
        if response.needs_otp {
            if let Some(password) = password {
                self.pending_otp = Some(PendingLogin {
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
        self.session = Some(session);
        self.pending_otp = None;
        Response::ok(id, Some(state))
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

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_core::desktop_ipc_contract::{PROTOCOL_VERSION, ResponseStatus};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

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

    #[tokio::test]
    async fn login_session_status_logout_round_trip_over_typed_bridge() {
        let (url, server) = serve_once(
            "200 OK",
            r#"{"success":true,"needs_otp":false,"token":"fictional-session-token","username":"owner","role":"owner","display_name":"Owner"}"#,
        );
        let vault = Arc::new(MemoryVault::default());
        let mut bridge =
            DesktopBridge::with_vault(&url, "fixture-fingerprint", vault.clone()).unwrap();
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
        let mut bridge = DesktopBridge::with_vault(&url, "fixture-fingerprint", vault).unwrap();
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
}
