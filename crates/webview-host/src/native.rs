//! Native WebView2 (Windows) / WKWebView (macOS) shell using Wry.
//!
//! The local Vite bundle is served through one custom scheme; no dev server or
//! arbitrary file URL is used. `POST /__atlas/ipc` is the only bridge endpoint.
//! Linux is intentionally not compiled here yet and keeps the egui fallback.

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::bridge::{DesktopBridge, IpcDispatcher};
use atlas_core::desktop_ipc_contract::{Response, parse_request};
use atlas_core::web_dist::{IPC_PATH, WebBundle, WebBundleError};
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
  window.atlasDesktop = Object.freeze({
    getCapabilities: () => request("get_capabilities", {}),
    login: (username, password) => request("login", { username, password }),
    verifyOtp: (code) => request("verify_otp", { code }),
    getSessionStatus: () => request("get_session_status", {}),
    logout: () => request("logout", {}),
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
    let bundle = Arc::new(WebBundle::open(dist).map_err(|error| error.to_string())?);
    let bridge = Arc::new(DesktopBridge::new(server_url, fingerprint).map_err(str::to_owned)?);
    let ipc = IpcDispatcher::spawn(bridge, IPC_REQUEST_TIMEOUT);
    let mut event_loop: EventLoop<()> = EventLoop::new();
    let loop_proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Atlas Commerce")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
        .build(&event_loop)
        .map_err(|error| format!("window unavailable: {error}"))?;

    let asset_bundle = Arc::clone(&bundle);
    let csp_server_url = server_url.to_owned();
    let script = if smoke_test {
        format!("{BRIDGE_INIT_SCRIPT}\n{SMOKE_SCRIPT}")
    } else {
        BRIDGE_INIT_SCRIPT.to_owned()
    };
    let smoke_ok = Arc::new(AtomicBool::new(false));
    let smoke_failed = Arc::new(AtomicBool::new(false));
    let title_ok = Arc::clone(&smoke_ok);
    let title_failed = Arc::clone(&smoke_failed);
    let mut context = WebContext::new(smoke_test.then(|| {
        std::env::temp_dir().join(format!(
            "atlas-webview-smoke-profile-{}",
            std::process::id()
        ))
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
        .with_url("atlas://localhost/");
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
}
