//! Provisional, disconnected desktop IPC types.
//!
//! The pinned web app does not yet implement this contract. No transport,
//! WebView, origin validation, authorization, dispatcher to storage or vault,
//! or frontend compatibility is provided by this module.

use serde::{Deserialize, Serialize};

/// Experimental protocol revision, not yet negotiated with the web app.
pub const PROTOCOL_VERSION: u16 = 1;
/// Limit parsing before deserialization; the host must impose its own limits too.
pub const MAX_REQUEST_BYTES: usize = 4096;

/// Facts about the current build's WebView integration. Both flags remain
/// false because the pinned `web/atlas-commerce` `dist/` is not mounted and no
/// live login IPC round trip is wired or tested end to end yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrationReadiness {
    /// The pinned local `dist/` is actually served in a WebView.
    pub web_dist_mounted: bool,
    /// Login requests reach a real, origin-checked host and return a session
    /// through a validated round trip.
    pub live_login_ipc: bool,
}

impl IntegrationReadiness {
    /// Truthful readiness for this provisional contract revision.
    pub const CURRENT: Self = Self {
        web_dist_mounted: false,
        live_login_ipc: false,
    };
}

/// Non-secret placeholder operations; none is currently implemented.
/// The pinned web frontend does not currently send these IPC messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    /// Ask what a future host supports.
    GetCapabilities,
    /// Ask for non-secret display preferences.
    GetDisplayPreferences,
    /// Ask a future host to initiate login; no credentials are carried here.
    BeginLogin,
    /// Ask a future host about session status; no token is returned here.
    GetSessionStatus,
}

/// A request envelope with no arbitrary data, credentials, or file paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Protocol revision requested by the frontend.
    pub version: u16,
    /// Caller-supplied correlation number, not an authorization token.
    pub id: u64,
    /// One explicitly enumerated operation.
    pub operation: RequestKind,
}

/// Placeholder result. No request currently reaches any backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStatus {
    /// The requested operation has not been implemented.
    Unsupported,
}

/// A response containing only a correlation number and a generic status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    /// Protocol revision of this placeholder response.
    pub version: u16,
    /// Correlation number copied from the request.
    pub id: u64,
    /// Generic response without sensitive diagnostic details.
    pub status: ResponseStatus,
}

/// Parse errors deliberately omit untrusted input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ContractError {
    /// Message is too large, malformed, or contains an unsupported operation.
    #[error("invalid IPC request")]
    InvalidRequest,
    /// The requested version has not been defined.
    #[error("unsupported IPC version")]
    UnsupportedVersion,
}

/// Parse the experimental envelope only. This is not an origin or frame check.
pub fn parse_request(bytes: &[u8]) -> Result<Request, ContractError> {
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(ContractError::InvalidRequest);
    }
    let request: Request =
        serde_json::from_slice(bytes).map_err(|_| ContractError::InvalidRequest)?;
    if request.version != PROTOCOL_VERSION {
        return Err(ContractError::UnsupportedVersion);
    }
    Ok(request)
}

/// Return a fail-closed placeholder; this does not dispatch to any backend.
#[must_use]
pub fn unsupported_response(request: &Request) -> Response {
    Response {
        version: PROTOCOL_VERSION,
        id: request.id,
        status: ResponseStatus::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip_and_fail_closed_response() {
        for operation in [
            RequestKind::GetCapabilities,
            RequestKind::GetDisplayPreferences,
            RequestKind::BeginLogin,
            RequestKind::GetSessionStatus,
        ] {
            let request = Request {
                version: PROTOCOL_VERSION,
                id: 7,
                operation,
            };
            let parsed = parse_request(&serde_json::to_vec(&request).unwrap()).unwrap();
            assert_eq!(parsed, request);
            let response = unsupported_response(&parsed);
            assert_eq!(response.status, ResponseStatus::Unsupported);
            assert_eq!(
                serde_json::from_slice::<Response>(&serde_json::to_vec(&response).unwrap())
                    .unwrap(),
                response
            );
        }
    }

    #[test]
    fn login_and_session_placeholders_have_stable_fail_closed_wire_shapes() {
        for (operation, name) in [
            (RequestKind::BeginLogin, "begin_login"),
            (RequestKind::GetSessionStatus, "get_session_status"),
        ] {
            let request = Request {
                version: PROTOCOL_VERSION,
                id: 42,
                operation,
            };
            let wire = format!(r#"{{"version":1,"id":42,"operation":"{name}"}}"#);
            assert_eq!(serde_json::to_string(&request).unwrap(), wire);
            let parsed = parse_request(wire.as_bytes()).unwrap();
            assert_eq!(parsed, request);
            let response = unsupported_response(&parsed);
            let response_wire = r#"{"version":1,"id":42,"status":"unsupported"}"#;
            assert_eq!(serde_json::to_string(&response).unwrap(), response_wire);
            assert_eq!(
                serde_json::from_str::<Response>(response_wire).unwrap(),
                response
            );
            assert!(
                serde_json::from_str::<Response>(
                    r#"{"version":1,"id":42,"status":"unsupported","token":"fixture"}"#
                )
                .is_err()
            );
        }
    }

    #[test]
    fn login_and_session_parse_errors_fail_closed_without_echoing_payloads() {
        for name in ["begin_login", "get_session_status"] {
            let unknown_field = format!(
                r#"{{"version":1,"id":42,"operation":"{name}","password":"fixture-value"}}"#
            );
            let error = parse_request(unknown_field.as_bytes()).unwrap_err();
            assert_eq!(error, ContractError::InvalidRequest);
            assert_eq!(error.to_string(), "invalid IPC request");
            let future_version = format!(r#"{{"version":2,"id":42,"operation":"{name}"}}"#);
            let error = parse_request(future_version.as_bytes()).unwrap_err();
            assert_eq!(error, ContractError::UnsupportedVersion);
            assert_eq!(error.to_string(), "unsupported IPC version");
        }
        assert_eq!(parse_request(&[0xff]), Err(ContractError::InvalidRequest));
        assert_eq!(
            parse_request(&vec![b'x'; MAX_REQUEST_BYTES + 1]),
            Err(ContractError::InvalidRequest)
        );
    }

    #[test]
    fn rejects_extra_fields_unknown_operations_versions_and_oversized_payloads() {
        for input in [
            r#"{"version":1,"id":1,"operation":"get_capabilities","token":"fixture"}"#,
            r#"{"version":1,"id":1,"operation":"write_credentials"}"#,
            r#"{"version":1,"id":1,"operation":"begin_login","password":"fixture"}"#,
            r#"{"version":1,"id":1,"operation":"get_session_status","access_token":"fixture"}"#,
            r#"{"version":1,"id":1,"operation":{"get_capabilities":{}}}"#,
            "not json",
        ] {
            assert_eq!(
                parse_request(input.as_bytes()),
                Err(ContractError::InvalidRequest)
            );
        }
        assert_eq!(
            parse_request(br#"{"version":2,"id":1,"operation":"get_capabilities"}"#),
            Err(ContractError::UnsupportedVersion)
        );
        assert_eq!(
            parse_request(&vec![b' '; MAX_REQUEST_BYTES + 1]),
            Err(ContractError::InvalidRequest)
        );
    }

    #[test]
    fn web_dist_mount_and_live_login_round_trip_are_not_claimed_ready() {
        let readiness = IntegrationReadiness::CURRENT;
        assert!(!readiness.web_dist_mounted);
        assert!(!readiness.live_login_ipc);
        for operation in [
            RequestKind::GetCapabilities,
            RequestKind::GetDisplayPreferences,
            RequestKind::BeginLogin,
            RequestKind::GetSessionStatus,
        ] {
            let request = Request {
                version: PROTOCOL_VERSION,
                id: 1,
                operation,
            };
            let response = unsupported_response(&request);
            assert_eq!(response.status, ResponseStatus::Unsupported);
        }
    }
}
