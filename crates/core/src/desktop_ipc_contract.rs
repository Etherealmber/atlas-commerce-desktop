//! Typed JSON contract for the local WebView ↔ Rust desktop bridge.
//!
//! The bridge is served only from the WebView's local custom-scheme origin.
//! It carries credentials only in the in-memory login/OTP request and never
//! returns a session token to the frontend. Rust remains responsible for
//! origin checks, limits, error mapping, OS-vault storage and logging policy.
//! The pinned `web/atlas-commerce` adapter uses these operations from the real
//! login/OTP UI and reads only the token-free session projection. A separate
//! Rust-managed `/api/` proxy injects the vault token for authenticated API
//! calls; these shapes still never carry a raw token.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Versioned wire revision for the typed bridge. Bumped after the placeholder
/// protocol to distinguish the real login/session operations.
pub const PROTOCOL_VERSION: u16 = 2;
/// Reject large bodies before JSON parsing.
pub const MAX_REQUEST_BYTES: usize = 4096;
/// Bound the serialized response before the host sends it.
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024;

/// Operations accepted by the mounted-app bridge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Request {
    GetCapabilities {
        version: u16,
        id: u64,
    },
    Login {
        version: u16,
        id: u64,
        username: String,
        password: String,
    },
    VerifyOtp {
        version: u16,
        id: u64,
        code: String,
    },
    GetSessionStatus {
        version: u16,
        id: u64,
    },
    Logout {
        version: u16,
        id: u64,
    },
}

impl fmt::Debug for Request {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Request({}, id={})", self.operation(), self.id())
    }
}

impl Request {
    #[must_use]
    pub fn id(&self) -> u64 {
        match self {
            Self::GetCapabilities { id, .. }
            | Self::Login { id, .. }
            | Self::VerifyOtp { id, .. }
            | Self::GetSessionStatus { id, .. }
            | Self::Logout { id, .. } => *id,
        }
    }

    #[must_use]
    pub fn version(&self) -> u16 {
        match self {
            Self::GetCapabilities { version, .. }
            | Self::Login { version, .. }
            | Self::VerifyOtp { version, .. }
            | Self::GetSessionStatus { version, .. }
            | Self::Logout { version, .. } => *version,
        }
    }

    #[must_use]
    pub fn operation(&self) -> &'static str {
        match self {
            Self::GetCapabilities { .. } => "get_capabilities",
            Self::Login { .. } => "login",
            Self::VerifyOtp { .. } => "verify_otp",
            Self::GetSessionStatus { .. } => "get_session_status",
            Self::Logout { .. } => "logout",
        }
    }
}

/// Parse errors deliberately omit untrusted input and credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ContractError {
    #[error("invalid IPC request")]
    InvalidRequest,
    #[error("unsupported IPC version")]
    UnsupportedVersion,
}

fn allowed_keys(operation: &str) -> Option<&'static [&'static str]> {
    match operation {
        "get_capabilities" => Some(&["version", "id", "operation"]),
        "login" => Some(&["version", "id", "operation", "username", "password"]),
        "verify_otp" => Some(&["version", "id", "operation", "code"]),
        "get_session_status" => Some(&["version", "id", "operation"]),
        "logout" => Some(&["version", "id", "operation"]),
        _ => None,
    }
}

/// Parse and validate one request envelope. Unknown fields, operations or
/// credentials in the wrong operation are refused before any dispatch.
///
/// # Errors
/// The envelope is oversized, malformed, has an unsupported version or fails
/// operation-specific field bounds.
pub fn parse_request(bytes: &[u8]) -> Result<Request, ContractError> {
    if bytes.is_empty() || bytes.len() > MAX_REQUEST_BYTES {
        return Err(ContractError::InvalidRequest);
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| ContractError::InvalidRequest)?;
    let object = value.as_object().ok_or(ContractError::InvalidRequest)?;
    let operation = object
        .get("operation")
        .and_then(serde_json::Value::as_str)
        .ok_or(ContractError::InvalidRequest)?;
    let allowed = allowed_keys(operation).ok_or(ContractError::InvalidRequest)?;
    if object
        .keys()
        .any(|key| !allowed.iter().any(|allowed| allowed == key))
    {
        return Err(ContractError::InvalidRequest);
    }
    let version = object
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .ok_or(ContractError::InvalidRequest)?;
    if version != PROTOCOL_VERSION {
        return Err(ContractError::UnsupportedVersion);
    }
    let request: Request =
        serde_json::from_value(value).map_err(|_| ContractError::InvalidRequest)?;
    match &request {
        Request::Login {
            username, password, ..
        } if username.trim().is_empty()
            || username.len() > 512
            || username.chars().any(char::is_control)
            || password.is_empty()
            || password.len() > 1024 =>
        {
            return Err(ContractError::InvalidRequest);
        }
        Request::VerifyOtp { code, .. } if code.trim().is_empty() || code.len() > 32 => {
            return Err(ContractError::InvalidRequest);
        }
        _ => {}
    }
    Ok(request)
}

/// Stable response status. Transport errors are still JSON envelopes so the
/// frontend never has to parse backend exception text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStatus {
    Ok,
    Error,
}

/// Non-secret authenticated session projection returned to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionState {
    Anonymous,
    Authenticated {
        username: String,
        role: String,
        #[serde(default)]
        display_name: String,
        server_url: String,
    },
}

/// Capability advertisement; real operations are advertised only by a host
/// that actually wires them. The default host implementation advertises the
/// operations implemented in this PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub login: bool,
    pub verify_otp: bool,
    pub logout: bool,
    pub session_status: bool,
}

impl Capabilities {
    #[must_use]
    pub const fn wired() -> Self {
        Self {
            login: true,
            verify_otp: true,
            logout: true,
            session_status: true,
        }
    }
}

/// Allowlisted frontend-facing error classification. Backend transport text,
/// paths, tokens and server payloads never cross this contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidCredentials,
    OtpRequired,
    InvalidOtp,
    RateLimited,
    VaultUnavailable,
    Transport,
    Timeout,
    Cancelled,
    Internal,
}

/// Correlation response. `session` is present for login, OTP verification and
/// session status; `capabilities` is present for capability queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub version: u16,
    pub id: u64,
    pub status: ResponseStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorCode>,
}

impl Response {
    #[must_use]
    pub fn ok(id: u64, session: Option<SessionState>) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            status: ResponseStatus::Ok,
            session,
            capabilities: None,
            error: None,
        }
    }

    #[must_use]
    pub fn capabilities(id: u64, capabilities: Capabilities) -> Self {
        Self {
            capabilities: Some(capabilities),
            ..Self::ok(id, None)
        }
    }

    #[must_use]
    pub fn error(id: u64, error: ErrorCode) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            status: ResponseStatus::Error,
            session: None,
            capabilities: None,
            error: Some(error),
        }
    }

    /// Bounded serialization used by the custom-scheme handler.
    ///
    /// # Errors
    /// Serialization fails or the response exceeds `MAX_RESPONSE_BYTES`.
    pub fn to_json(&self) -> Result<Vec<u8>, &'static str> {
        let bytes = serde_json::to_vec(self).map_err(|_| "response serialization failed")?;
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err("response too large");
        }
        Ok(bytes)
    }
}

/// Facts about the current build's WebView integration. Both flags are true
/// only for Windows/macOS builds where the default packaged shell mounts the
/// pinned bundle, the web-core adapter calls the bridge, and a real mounted
/// frontend login/OTP/API/logout smoke runs in CI. Linux stays false because
/// its WebView host is compile-time gated. See docs/DEVICE-OFFLINE-STATUS.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrationReadiness {
    pub web_dist_mounted: bool,
    pub live_login_ipc: bool,
}

impl IntegrationReadiness {
    pub const CURRENT: Self = Self {
        web_dist_mounted: cfg!(any(target_os = "windows", target_os = "macos")),
        live_login_ipc: cfg!(any(target_os = "windows", target_os = "macos")),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_operations_round_trip_over_the_typed_wire() {
        let requests = [
            Request::GetCapabilities {
                version: PROTOCOL_VERSION,
                id: 1,
            },
            Request::Login {
                version: PROTOCOL_VERSION,
                id: 2,
                username: "owner".to_owned(),
                password: "fixture-password".to_owned(),
            },
            Request::VerifyOtp {
                version: PROTOCOL_VERSION,
                id: 3,
                code: "123456".to_owned(),
            },
            Request::GetSessionStatus {
                version: PROTOCOL_VERSION,
                id: 4,
            },
            Request::Logout {
                version: PROTOCOL_VERSION,
                id: 5,
            },
        ];
        for request in requests {
            let bytes = serde_json::to_vec(&request).unwrap();
            assert_eq!(parse_request(&bytes).unwrap(), request);
        }
    }

    #[test]
    fn login_request_debug_redacts_password_and_response_has_no_token_field() {
        let request = Request::Login {
            version: PROTOCOL_VERSION,
            id: 8,
            username: "owner".to_owned(),
            password: "super-secret-fixture".to_owned(),
        };
        let debug = format!("{request:?}");
        assert!(debug.contains("login"));
        assert!(!debug.contains("super-secret-fixture"));
        let response = Response::ok(
            8,
            Some(SessionState::Authenticated {
                username: "owner".to_owned(),
                role: "owner".to_owned(),
                display_name: "Owner".to_owned(),
                server_url: "https://shop.example".to_owned(),
            }),
        );
        let json = String::from_utf8(response.to_json().unwrap()).unwrap();
        assert!(!json.contains("token"));
        assert!(json.contains("authenticated"));
        assert!(
            serde_json::from_str::<Response>(
                r#"{"version":2,"id":8,"status":"ok","token":"nope"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_credentials_in_wrong_operation_extra_fields_and_bad_bounds() {
        for input in [
            r#"{"version":2,"id":1,"operation":"get_capabilities","password":"fixture"}"#,
            r#"{"version":2,"id":1,"operation":"get_session_status","access_token":"fixture"}"#,
            r#"{"version":2,"id":1,"operation":"write_credentials"}"#,
            r#"{"version":2,"id":1,"operation":"login","username":"owner"}"#,
            r#"{"version":2,"id":1,"operation":"login","username":"","password":"fixture"}"#,
            r#"{"version":2,"id":1,"operation":"verify_otp","code":""}"#,
            "not json",
        ] {
            assert_eq!(
                parse_request(input.as_bytes()),
                Err(ContractError::InvalidRequest),
                "{input}"
            );
        }
        assert_eq!(
            parse_request(br#"{"version":1,"id":1,"operation":"get_session_status"}"#),
            Err(ContractError::UnsupportedVersion)
        );
        assert_eq!(
            parse_request(&vec![b' '; MAX_REQUEST_BYTES + 1]),
            Err(ContractError::InvalidRequest)
        );
    }

    #[test]
    fn error_vocabulary_is_stable_and_does_not_echo_backend_messages() {
        for (code, name) in [
            (ErrorCode::InvalidCredentials, "invalid_credentials"),
            (ErrorCode::OtpRequired, "otp_required"),
            (ErrorCode::InvalidOtp, "invalid_otp"),
            (ErrorCode::RateLimited, "rate_limited"),
            (ErrorCode::VaultUnavailable, "vault_unavailable"),
            (ErrorCode::Transport, "transport"),
            (ErrorCode::Timeout, "timeout"),
            (ErrorCode::Cancelled, "cancelled"),
            (ErrorCode::Internal, "internal"),
        ] {
            let response = Response::error(9, code);
            let json = String::from_utf8(response.to_json().unwrap()).unwrap();
            assert!(json.contains(name));
            assert!(!json.contains("reqwest"));
            assert!(!json.contains("token"));
        }
    }

    #[test]
    fn readiness_matches_verified_webview_platforms() {
        let readiness = IntegrationReadiness::CURRENT;
        let supported = cfg!(any(target_os = "windows", target_os = "macos"));
        assert_eq!(readiness.web_dist_mounted, supported);
        assert_eq!(readiness.live_login_ipc, supported);
    }
}
