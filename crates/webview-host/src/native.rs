//! Native WebView2 (Windows) / WKWebView (macOS) shell using Wry.
//!
//! The local Vite bundle is served through one custom scheme; no dev server or
//! arbitrary file URL is used. `POST /__atlas/ipc` is the typed login/session
//! bridge; `/__atlas/api` and the same-origin `/api/` route forward HTTP
//! requests with a token injected only inside Rust.
//! Linux is intentionally not compiled here yet and keeps the egui fallback.

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::bridge::{
    ApiProxyCall, ApiProxyDispatcher, ApiProxyReply, ApiProxyRequest, DesktopBridge, IpcDispatcher,
};
use atlas_core::desktop_ipc_contract::{Response, parse_request};
use atlas_core::web_dist::{API_PROXY_PATH, IPC_PATH, WebBundle, WebBundleError};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::http::{Method, Response as HttpResponse, StatusCode, header::CONTENT_TYPE};
use wry::{WebContext, WebViewBuilder};

/// Preload API injected into the local document. Passwords are passed through
/// the local custom-scheme request only; responses never carry a token.
pub const BRIDGE_INIT_SCRIPT: &str = r#"
(() => {
  const pending = new Map();
  let nextId = 1;
  async function request(operation, fields) {
    const id = nextId++;
    const response = await fetch("/__atlas/ipc", {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ version: 2, id, operation, ...fields }),
    });
    if (!response.ok) throw new Error("desktop_ipc_unavailable");
    return await response.json();
  }
  async function apiRequest(input) {
    const response = await fetch("/__atlas/api", {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        path: String(input?.path || ""),
        method: String(input?.method || "GET"),
        headers: input?.headers || {},
        body: typeof input?.body === "string" ? input.body : null,
      }),
      signal: input?.signal,
    });
    if (!response.ok) throw new Error("desktop_api_unavailable");
    return await response.json();
  }
  window.atlasDesktop = Object.freeze({
    getCapabilities: () => request("get_capabilities", {}),
    login: (username, password) => request("login", { username, password }),
    verifyOtp: (code) => request("verify_otp", { code }),
    getSessionStatus: () => request("get_session_status", {}),
    logout: () => request("logout", {}),
    apiRequest,
  });
})();
"#;

/// Appended only in `--smoke-test`: mounts the real bundle, checks that React
/// rendered into `#root`, and performs one live `get_capabilities` IPC round
/// trip. The title is the only signal read by Rust; no credential is involved.
const SMOKE_SCRIPT: &str = r#"
(() => {
  const fail = (stage, detail) => {
    document.title = "ATLAS_WEBVIEW_SMOKE_FAIL|" + stage + "|" + String(detail || "").slice(0, 400);
  };
  window.addEventListener("error", (event) => fail("window-error", event.message));
  window.addEventListener("unhandledrejection", (event) => fail("rejection", event.reason));
  setTimeout(() => fail("timeout", "probe did not finish"), 25000);
  window.addEventListener("load", () => {
    const deadline = Date.now() + 20000;
    const probe = async () => {
      const rendered = (document.getElementById("root")?.childElementCount ?? 0) > 0;
      if (!rendered && Date.now() < deadline) {
        setTimeout(probe, 250);
        return;
      }
      try {
        const response = await window.atlasDesktop.getCapabilities();
        if (response?.status === "ok" && response?.capabilities?.login && rendered) {
          document.title = "ATLAS_WEBVIEW_SMOKE_OK";
        } else {
          const root = document.getElementById("root");
          fail("capabilities", "root=" + rendered + "|url=" + location.href + "|title=" + document.title + "|html=" + (document.documentElement?.outerHTML.slice(0, 160) ?? "") + "|" + JSON.stringify(response));
        }
      } catch (error) {
        fail("fetch", error);
      }
    };
    setTimeout(probe, 250);
  });
})();
"#;

/// Appended only to the opt-in `--smoke-auth` harness. It drives the real
/// bundled login form, OTP form and logout menu through the frontend's
/// desktop adapter (never by calling the login/verify bridge directly). The
/// runtime values stay in the WebView only and the host uses an in-memory vault.
const SMOKE_AUTH_SCRIPT: &str = r##"
(() => {
  const fail = (stage, detail) => {
    document.title = "ATLAS_WEBVIEW_SMOKE_FAIL|" + stage + "|" + String(detail || "").slice(0, 400);
  };
  window.addEventListener("error", (event) => fail("window-error", event.message));
  window.addEventListener("unhandledrejection", (event) => fail("rejection", event.reason?.message || event.reason));
  setTimeout(() => fail("timeout", "real-frontend auth probe did not finish"), 65000);
  const config = window.__atlasSmokeAuth;
  const phase = (() => { try { return sessionStorage.getItem("atlas-smoke-phase") || "login"; } catch { return "login"; } })();
  const tokenWrites = [];
  try {
    const originalSetItem = Storage.prototype.setItem;
    Storage.prototype.setItem = function(key, value) {
      if (String(key) === "stock_auth_token") tokenWrites.push("stock_auth_token");
      return originalSetItem.call(this, key, value);
    };
    if (phase === "login") localStorage.setItem("atlas_welcome_completed", "true");
  } catch (error) { fail("setup", error?.message || error); }
  const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
  const waitFor = async (read, timeout, label) => {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      const value = read();
      if (value) return value;
      await sleep(100);
    }
    throw new Error("timeout_" + label);
  };
  const fill = (element, value) => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    if (!setter) throw new Error("input_value_setter_unavailable");
    setter.call(element, value);
    element.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const assertNoTokenStorage = () => {
    if (tokenWrites.length > 0) throw new Error("stock_auth_token_written");
    if (localStorage.getItem("stock_auth_token") !== null || sessionStorage.getItem("stock_auth_token") !== null) {
      throw new Error("stock_auth_token_present");
    }
    const text = JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]);
    if (text.includes(config.password) || text.includes(config.otp)) throw new Error("secret_in_web_storage");
    if (text.includes("desktop-session-managed-by-rust")) throw new Error("session_marker_in_web_storage");
  };
  const finishLogout = async () => {
    const usernameInput = await waitFor(() => document.querySelector("#username"), 20000, "login_form_after_logout");
    if (location.pathname !== "/login" || !usernameInput) throw new Error("logout_route_" + location.pathname);
    await sleep(300);
    const status = await window.atlasDesktop.getSessionStatus();
    if (status?.status !== "ok" || status?.session?.state !== "anonymous") throw new Error("bridge_session_not_anonymous_after_logout");
    if (localStorage.getItem("stock_auth_user") !== null || localStorage.getItem("stock_role") !== null) {
      throw new Error("ui_profile_state_not_cleared");
    }
    assertNoTokenStorage();
    sessionStorage.removeItem("atlas-smoke-phase");
    document.title = "ATLAS_WEBVIEW_SMOKE_OK";
  };
  const runLoginFlow = async () => {
    if (!config?.username || !config?.password || !config?.otp) throw new Error("missing_smoke_args");
    const usernameInput = await waitFor(() => document.querySelector("#username"), 20000, "username_input");
    const passwordInput = await waitFor(() => document.querySelector("#password"), 5000, "password_input");
    if (usernameInput.disabled || passwordInput.disabled) throw new Error("login_input_disabled");
    fill(usernameInput, config.username);
    fill(passwordInput, config.password);
    await sleep(150);
    const form = usernameInput.closest("form");
    const submit = form?.querySelector('button[type="submit"]');
    if (!submit || submit.disabled) throw new Error("login_submit_unavailable");
    submit.click();
    await sleep(150);
    const started = Date.now();
    const [caps, status] = await Promise.all([
      window.atlasDesktop.getCapabilities(),
      window.atlasDesktop.getSessionStatus(),
    ]);
    if (Date.now() - started > 1500) throw new Error("concurrent_calls_blocked");
    if (caps?.status !== "ok" || !(caps?.capabilities?.login && caps?.capabilities?.verify_otp && caps?.capabilities?.logout && caps?.capabilities?.session_status)) {
      throw new Error("capabilities_not_wired");
    }
    if (status?.status !== "ok" || status?.session?.state !== "anonymous") throw new Error("concurrent_status_invalid");
    const otpInput = await waitFor(() => document.querySelector('input[name="one-time-code"]'), 12000, "otp_input");
    fill(otpInput, config.otp);
    await sleep(150);
    const otpForm = otpInput.closest("form");
    const otpSubmit = otpForm?.querySelector('button[type="submit"]');
    if (!otpSubmit || otpSubmit.disabled) throw new Error("otp_submit_unavailable");
    otpSubmit.click();
    await waitFor(() => location.pathname !== "/login" && !location.pathname.startsWith("/welcome") && document.querySelector(".ac-topbar-user-btn"), 25000, "authenticated_shell");
    const authenticated = await window.atlasDesktop.getSessionStatus();
    if (authenticated?.status !== "ok" || authenticated?.session?.state !== "authenticated" || authenticated?.session?.username !== config.username) {
      throw new Error("session_not_authenticated_in_frontend");
    }
    if (Object.prototype.hasOwnProperty.call(authenticated, "token")) throw new Error("token_exposed_to_frontend");
    assertNoTokenStorage();
    const errorViaApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/error", method: "GET" });
    if (errorViaApi?.status !== 422 || errorViaApi?.body?.code !== "VALIDATION_TEST") throw new Error("api_error_status_not_forwarded");
    if (JSON.stringify(errorViaApi).includes("must-not-leak")) throw new Error("api_error_token_not_redacted");
    const errorViaFetch = await fetch("/api/proxy/error");
    const errorFetchBody = await errorViaFetch.json();
    if (errorViaFetch.status !== 422 || errorFetchBody?.code !== "VALIDATION_TEST") throw new Error("direct_error_status_not_forwarded");
    if (JSON.stringify(errorFetchBody).includes("must-not-leak")) throw new Error("direct_error_token_not_redacted");
    const binaryViaFetch = await fetch("/api/proxy/binary");
    const binaryBytes = Array.from(new Uint8Array(await binaryViaFetch.arrayBuffer()));
    if (binaryViaFetch.status !== 200 || binaryViaFetch.headers.get("content-type") !== "application/octet-stream" || JSON.stringify(binaryBytes) !== JSON.stringify([0, 1, 2, 127, 128, 255, 10, 13])) throw new Error("direct_binary_not_preserved");
    const binaryViaApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/binary", method: "GET" });
    if (binaryViaApi?.status !== 415 || binaryViaApi?.body?.code !== "desktop_binary_unsupported") throw new Error("api_binary_guard_missing");
    const streamViaApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/stream", method: "GET" });
    if (streamViaApi?.status !== 501 || streamViaApi?.body?.code !== "desktop_streaming_unsupported" || JSON.stringify(streamViaApi).includes("still-open")) throw new Error("api_stream_guard_missing");
    const streamViaFetch = await fetch("/api/proxy/stream");
    const streamFetchBody = await streamViaFetch.json();
    if (streamViaFetch.status !== 501 || streamFetchBody?.code !== "desktop_streaming_unsupported") throw new Error("direct_stream_guard_missing");
    const oversizedApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/oversized", method: "GET" });
    if (oversizedApi?.status !== 502 || oversizedApi?.body?.code !== "desktop_proxy_unavailable") throw new Error("api_oversized_response_not_rejected");
    const oversizedFetch = await fetch("/api/proxy/oversized");
    const oversizedFetchBody = await oversizedFetch.json();
    if (oversizedFetch.status !== 502 || oversizedFetchBody?.code !== "desktop_proxy_unavailable") throw new Error("direct_oversized_response_not_rejected");
    const hugeRequest = "x".repeat(33 * 1024 * 1024);
    let oversizedApiRejected = false;
    try { await window.atlasDesktop.apiRequest({ path: "/api/proxy/should-not-reach", method: "POST", headers: { "content-type": "text/plain" }, body: hugeRequest }); } catch { oversizedApiRejected = true; }
    if (!oversizedApiRejected) throw new Error("api_oversized_request_not_rejected");
    const oversizedDirect = await fetch("/api/proxy/should-not-reach", { method: "POST", headers: { "content-type": "text/plain" }, body: hugeRequest });
    if (oversizedDirect.status !== 413) throw new Error("direct_oversized_request_status_" + oversizedDirect.status);
    sessionStorage.setItem("atlas-smoke-phase", "logout-expected");
    const userButton = await waitFor(() => document.querySelector(".ac-topbar-user-btn"), 10000, "user_menu_button");
    userButton.click();
    const logoutItem = await waitFor(() => document.querySelector(".ac-user-dropdown-logout"), 5000, "logout_menu_item");
    logoutItem.click();
    const confirm = await waitFor(() => document.querySelector(".ac-confirm-ok"), 5000, "logout_confirm");
    confirm.click();
  };
  window.addEventListener("load", () => {
    void (async () => {
      try {
        if (!config?.username || !config?.password || !config?.otp) throw new Error("missing_smoke_args");
        if (phase === "logout-expected") await finishLogout();
        else await runLoginFlow();
      } catch (error) {
        fail("auth", error?.message || error);
      }
    })();
  });
})();
"##;

/// Build the runtime-only credentials for the opt-in authenticated smoke
/// probe. Values stay in the WebView initialization script and are never
/// logged by the host.
#[must_use]
pub fn smoke_auth_script(username: &str, password: &str, otp: &str) -> String {
    let config = serde_json::json!({
        "username": username,
        "password": password,
        "otp": otp,
    });
    format!("window.__atlasSmokeAuth = {config};\n{SMOKE_AUTH_SCRIPT}")
}

fn response(
    status: StatusCode,
    content_type: &'static str,
    body: Vec<u8>,
    csp: Option<&str>,
) -> HttpResponse<Cow<'static, [u8]>> {
    let mut builder = HttpResponse::builder()
        .status(status)
        .header(CONTENT_TYPE, content_type)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer");
    if let Some(policy) = csp {
        builder = builder.header("Content-Security-Policy", policy);
    }
    match builder.body(Cow::Owned(body)) {
        Ok(response) => response,
        Err(_) => {
            let mut fallback = HttpResponse::new(Cow::Borrowed(&b"response unavailable"[..]));
            *fallback.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            fallback
        }
    }
}

fn plain_error(status: StatusCode, message: &'static str) -> HttpResponse<Cow<'static, [u8]>> {
    response(
        status,
        "text/plain; charset=utf-8",
        message.as_bytes().to_vec(),
        None,
    )
}

fn json_error(status: StatusCode, body: &'static [u8]) -> HttpResponse<Cow<'static, [u8]>> {
    response(
        status,
        "application/json; charset=utf-8",
        body.to_vec(),
        None,
    )
}

fn asset_response(
    bundle: &WebBundle,
    path: &str,
    server_url: &str,
) -> HttpResponse<Cow<'static, [u8]>> {
    // The local desktop origin is already offline-capable. Leaving the web
    // PWA service worker active can intercept later navigations with its
    // cached "Offline" fallback on custom-scheme origins, so it is disabled.
    if path == "/sw.js" || path == "/service-worker.js" {
        return plain_error(StatusCode::NOT_FOUND, "Not found");
    }
    match bundle.get(path) {
        Ok(Some(asset)) if asset.is_html => {
            match bundle.content_security_policy(Some(server_url)) {
                Ok(csp) => response(StatusCode::OK, asset.content_type, asset.bytes, Some(&csp)),
                Err(_) => plain_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Content policy unavailable",
                ),
            }
        }
        Ok(Some(asset)) => response(StatusCode::OK, asset.content_type, asset.bytes, None),
        Ok(None) => plain_error(StatusCode::NOT_FOUND, "Not found"),
        Err(WebBundleError::UnsafePath) => plain_error(StatusCode::FORBIDDEN, "Forbidden"),
        Err(WebBundleError::TooLarge) => {
            plain_error(StatusCode::PAYLOAD_TOO_LARGE, "Asset too large")
        }
        Err(_) => plain_error(StatusCode::INTERNAL_SERVER_ERROR, "Asset unavailable"),
    }
}

/// Upper bound enforced by the worker for every IPC request.
pub const IPC_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

fn encode_response(response: Response) -> HttpResponse<Cow<'static, [u8]>> {
    match response.to_json() {
        Ok(json) => response_json(json),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            br#"{"error":"response_unavailable"}"#,
        ),
    }
}

fn response_json(body: Vec<u8>) -> HttpResponse<Cow<'static, [u8]>> {
    response(
        StatusCode::OK,
        "application/json; charset=utf-8",
        body,
        None,
    )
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

fn api_proxy_http_response(reply: ApiProxyReply) -> HttpResponse<Cow<'static, [u8]>> {
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = HttpResponse::builder()
        .status(status)
        .header("X-Content-Type-Options", "nosniff");
    for (name, value) in reply.headers {
        builder = builder.header(name, value);
    }
    builder.body(Cow::Owned(reply.body)).unwrap_or_else(|_| {
        plain_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "API response unavailable",
        )
    })
}

fn api_proxy_json_response(reply: ApiProxyReply) -> HttpResponse<Cow<'static, [u8]>> {
    let content_type = reply.headers.get("content-type").map(String::as_str);
    let media_type = content_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let is_json = content_type.is_some_and(is_json_media_type);
    let is_text = content_type.is_none()
        || media_type.starts_with("text/")
        || media_type.ends_with("+xml")
        || matches!(
            media_type.as_str(),
            "application/xml" | "application/javascript" | "application/x-www-form-urlencoded"
        );
    let Some(body) = (if is_json {
        Some(
            serde_json::from_slice::<serde_json::Value>(&reply.body)
                .unwrap_or(serde_json::Value::Null),
        )
    } else if is_text {
        std::str::from_utf8(&reply.body)
            .ok()
            .map(|text| serde_json::Value::String(text.to_owned()))
    } else {
        None
    }) else {
        // `DesktopApiResponse.body` is a JSON value. Do not silently turn
        // arbitrary binary bytes into lossy UTF-8: the direct `/api/*` route
        // forwards raw bytes exactly, while the JSON wrapper rejects them.
        let error = serde_json::json!({
            "status": 415_u16,
            "headers": { "content-type": "application/json; charset=utf-8" },
            "body": {
                "success": false,
                "code": "desktop_binary_unsupported",
                "error": "Utilisez le fetch direct pour les réponses binaires."
            }
        });
        return match serde_json::to_vec(&error) {
            Ok(bytes) => response_json(bytes),
            Err(_) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                br#"{"error":"response_unavailable"}"#,
            ),
        };
    };
    let envelope = serde_json::json!({
        "status": reply.status,
        "headers": reply.headers,
        "body": body,
    });
    match serde_json::to_vec(&envelope) {
        Ok(bytes) => response_json(bytes),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            br#"{"error":"response_unavailable"}"#,
        ),
    }
}

/// Run the local WebView shell until its window is closed.
///
/// # Errors
/// The bundle cannot be opened, the bridge cannot construct its client, or the
/// platform WebView cannot be created.
pub fn run(
    dist: &Path,
    server_url: &str,
    fingerprint: &str,
    smoke_test: bool,
) -> Result<(), String> {
    let bridge = Arc::new(DesktopBridge::new(server_url, fingerprint).map_err(str::to_owned)?);
    run_with_bridge(dist, server_url, bridge, smoke_test, None)
}

/// Run the shell with a caller-provided bridge and optional extra smoke
/// script. Production callers use [`run`] (OS vault); the authenticated smoke
/// test supplies an in-memory vault and a script that exercises the bridge.
///
/// # Errors
/// The bundle cannot be opened, the WebView cannot be created, or a smoke
/// probe reports failure.
pub fn run_with_bridge(
    dist: &Path,
    server_url: &str,
    bridge: Arc<DesktopBridge>,
    smoke_test: bool,
    extra_smoke_script: Option<&str>,
) -> Result<(), String> {
    let bundle = Arc::new(WebBundle::open(dist).map_err(|error| error.to_string())?);
    let bootstrap = serde_json::to_string(&bridge.session_projection())
        .unwrap_or_else(|_| r#"{"state":"anonymous"}"#.to_owned());
    let ipc = IpcDispatcher::spawn(Arc::clone(&bridge), IPC_REQUEST_TIMEOUT);
    let api_proxy = ApiProxyDispatcher::spawn(bridge, IPC_REQUEST_TIMEOUT);
    let mut event_loop: EventLoop<()> = EventLoop::new();
    let loop_proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Atlas Commerce")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
        .build(&event_loop)
        .map_err(|error| format!("window unavailable: {error}"))?;

    let asset_bundle = Arc::clone(&bundle);
    let csp_server_url = server_url.to_owned();
    let base_script = format!("window.__atlasDesktopSession = {bootstrap};\n{BRIDGE_INIT_SCRIPT}");
    let script = match (smoke_test, extra_smoke_script) {
        (_, Some(extra)) => format!("{base_script}\n{extra}"),
        (true, None) => format!("{base_script}\n{SMOKE_SCRIPT}"),
        (false, None) => base_script,
    };
    let smoke_ok = Arc::new(AtomicBool::new(false));
    let smoke_failed = Arc::new(AtomicBool::new(false));
    let title_ok = Arc::clone(&smoke_ok);
    let title_failed = Arc::clone(&smoke_failed);
    let mut context = WebContext::new(smoke_test.then(|| {
        let profile = std::env::temp_dir().join(format!(
            "atlas-webview-smoke-profile-{}",
            std::process::id()
        ));
        // Smoke profiles are disposable and a previous crashed run with the
        // same PID must not leak a phase marker or session into this run.
        let _ = std::fs::remove_dir_all(&profile);
        profile
    }));
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_initialization_script(script)
        .with_asynchronous_custom_protocol("atlas".into(), move |_id, request, responder| {
            if smoke_test {
                if let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(std::env::temp_dir().join("atlas-smoke-requests.log"))
                {
                    use std::io::Write;
                    let _ = writeln!(log, "{} {}", request.method(), request.uri());
                }
                eprintln!(
                    "webview smoke request: {} {}",
                    request.method(),
                    request.uri().path()
                );
            }
            if request.uri().path() == IPC_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                let request = match parse_request(request.body()) {
                    Ok(request) => request,
                    Err(_) => {
                        responder.respond(json_error(
                            StatusCode::BAD_REQUEST,
                            br#"{"error":"invalid_request"}"#,
                        ));
                        return;
                    }
                };
                // Enqueue and return to the WebView event loop immediately.
                ipc.dispatch(request, move |response| {
                    responder.respond(encode_response(response));
                });
                return;
            }
            if request.uri().path() == API_PROXY_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                if request.body().len()
                    > atlas_api::proxy::MAX_PROXY_REQUEST_BYTES + 2 * 1024 * 1024
                {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                let parsed = match serde_json::from_slice::<ApiProxyRequest>(request.body()) {
                    Ok(parsed) => parsed,
                    Err(_) => {
                        responder.respond(json_error(
                            StatusCode::BAD_REQUEST,
                            br#"{"error":"invalid_api_request"}"#,
                        ));
                        return;
                    }
                };
                let call = parsed.into_call();
                if call
                    .body
                    .as_ref()
                    .is_some_and(|body| body.len() > atlas_api::proxy::MAX_PROXY_REQUEST_BYTES)
                {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                api_proxy.dispatch(call, move |reply| {
                    responder.respond(api_proxy_json_response(reply));
                });
                return;
            }
            if request.uri().path().starts_with("/api/") {
                if request.body().len() > atlas_api::proxy::MAX_PROXY_REQUEST_BYTES {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                let path = request.uri().path_and_query().map_or_else(
                    || request.uri().path().to_owned(),
                    |value| value.as_str().to_owned(),
                );
                let method = request.method().as_str().to_owned();
                let headers = request
                    .headers()
                    .iter()
                    .filter_map(|(name, value)| {
                        value
                            .to_str()
                            .ok()
                            .map(|value| (name.as_str().to_owned(), value.to_owned()))
                    })
                    .collect();
                let body = if request.body().is_empty() {
                    None
                } else {
                    Some(request.body().to_vec())
                };
                api_proxy.dispatch(
                    ApiProxyCall {
                        path,
                        method,
                        headers,
                        body,
                    },
                    move |reply| {
                        responder.respond(api_proxy_http_response(reply));
                    },
                );
                return;
            }
            if *request.method() != Method::GET && *request.method() != Method::HEAD {
                responder.respond(plain_error(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "Method not allowed",
                ));
                return;
            }
            let path = request.uri().path().to_owned();
            responder.respond(asset_response(&asset_bundle, &path, &csp_server_url));
        })
        .with_url(if smoke_test && extra_smoke_script.is_some() {
            "atlas://localhost/login"
        } else {
            "atlas://localhost/"
        });
    #[cfg(target_os = "windows")]
    {
        use wry::WebViewBuilderExtWindows;
        builder = builder.with_https_scheme(true);
    }
    if smoke_test {
        builder = builder.with_on_page_load_handler(move |event, url| {
            let stage = match event {
                wry::PageLoadEvent::Started => "started",
                wry::PageLoadEvent::Finished => "finished",
            };
            eprintln!("webview smoke page load: {stage} {url}");
        });
        builder = builder.with_document_title_changed_handler(move |title| {
            if title == "ATLAS_WEBVIEW_SMOKE_OK" {
                title_ok.store(true, Ordering::SeqCst);
            } else if title.starts_with("ATLAS_WEBVIEW_SMOKE_FAIL") {
                eprintln!("webview smoke title: {title}");
                title_failed.store(true, Ordering::SeqCst);
            }
            if title.starts_with("ATLAS_WEBVIEW_SMOKE_") {
                let _ = loop_proxy.send_event(());
            }
        });
    }
    let _webview = builder
        .build(&window)
        .map_err(|error| format!("webview unavailable: {error}"))?;

    let smoke_ok_for_loop = Arc::clone(&smoke_ok);
    event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if smoke_test
            && (smoke_ok_for_loop.load(Ordering::SeqCst) || smoke_failed.load(Ordering::SeqCst))
        {
            *control_flow = ControlFlow::Exit;
            return;
        }
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
    if smoke_test && !smoke_ok.load(Ordering::SeqCst) {
        return Err("webview smoke test did not complete with a local bundle and IPC reply".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_script_is_typed_and_never_embeds_a_token() {
        assert!(BRIDGE_INIT_SCRIPT.contains("window.atlasDesktop"));
        assert!(BRIDGE_INIT_SCRIPT.contains("getSessionStatus"));
        assert!(BRIDGE_INIT_SCRIPT.contains("verifyOtp"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("token"));
        assert!(BRIDGE_INIT_SCRIPT.contains("/__atlas/ipc"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("localStorage"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("sessionStorage"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("indexedDB"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("console."));
    }

    #[test]
    fn html_responses_carry_the_computed_csp_header_and_nosniff() {
        let typed = response(
            StatusCode::OK,
            "text/html; charset=utf-8",
            b"<html></html>".to_vec(),
            Some("default-src 'self'; script-src 'self' 'sha256-AAAA'"),
        );
        assert_eq!(
            typed
                .headers()
                .get("Content-Security-Policy")
                .unwrap()
                .to_str()
                .unwrap(),
            "default-src 'self'; script-src 'self' 'sha256-AAAA'"
        );
        assert_eq!(
            typed
                .headers()
                .get("X-Content-Type-Options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
        let asset = response(
            StatusCode::OK,
            "text/javascript; charset=utf-8",
            b"export {}".to_vec(),
            None,
        );
        assert!(asset.headers().get("Content-Security-Policy").is_none());
    }

    #[test]
    fn api_proxy_helpers_forward_errors_and_guard_binary_json_wrapper() {
        use std::collections::BTreeMap;

        let headers = BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]);
        let wrapped = api_proxy_json_response(ApiProxyReply {
            status: 409,
            headers: headers.clone(),
            body: br#"{"success":false,"code":"STALE_REVISION"}"#.to_vec(),
        });
        assert_eq!(wrapped.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_slice(wrapped.body()).unwrap();
        assert_eq!(value["status"], 409);
        assert_eq!(value["body"]["code"], "STALE_REVISION");

        let binary_bytes = vec![0_u8, 1, 2, 0x80, 0xff, 0];
        let direct = api_proxy_http_response(ApiProxyReply {
            status: 418,
            headers: BTreeMap::from([(
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            )]),
            body: binary_bytes.clone(),
        });
        assert_eq!(direct.status(), StatusCode::IM_A_TEAPOT);
        assert_eq!(
            direct.headers().get("content-type").unwrap(),
            "application/octet-stream"
        );
        assert_eq!(direct.body().as_ref(), binary_bytes.as_slice());

        let guarded = api_proxy_json_response(ApiProxyReply {
            status: 200,
            headers: BTreeMap::from([(
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            )]),
            body: binary_bytes,
        });
        let value: serde_json::Value = serde_json::from_slice(guarded.body()).unwrap();
        assert_eq!(value["status"], 415);
        assert_eq!(value["body"]["code"], "desktop_binary_unsupported");
        assert_eq!(
            value["headers"]["content-type"],
            "application/json; charset=utf-8"
        );

        let text = api_proxy_json_response(ApiProxyReply {
            status: 200,
            headers: BTreeMap::from([("content-type".to_owned(), "text/plain".to_owned())]),
            body: b"plain text".to_vec(),
        });
        let value: serde_json::Value = serde_json::from_slice(text.body()).unwrap();
        assert_eq!(value["body"], "plain text");
    }
}
