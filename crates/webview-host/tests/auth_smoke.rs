#![cfg(any(target_os = "windows", target_os = "macos"))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Expected {
    username: String,
    password: String,
    otp: String,
    token: String,
}

#[derive(Clone)]
struct Seen {
    method: String,
    path: String,
    real_token: bool,
    sentinel_token: bool,
}

struct MockState {
    expected: Expected,
    seen: Mutex<Vec<Seen>>,
}

fn read_request(socket: &mut TcpStream) -> String {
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

fn send_bytes(socket: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = socket.write_all(headers.as_bytes());
    let _ = socket.write_all(body);
}

fn send_response(socket: &mut TcpStream, status: &str, body: &str) {
    send_bytes(socket, status, "application/json", body.as_bytes());
}

fn handle_connection(mut socket: TcpStream, state: Arc<MockState>) {
    let request = read_request(&mut socket);
    let (head, body) = request.split_once("\r\n\r\n").unwrap_or((&request, ""));
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let path = parts
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
        .to_owned();
    let headers = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect::<Vec<_>>();
    let authorization = headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str())
        .unwrap_or_default();
    let expected_auth = format!("Bearer {}", state.expected.token);
    let real_token = authorization == expected_auth;
    let sentinel_token = authorization.contains("desktop-session-managed-by-rust");
    state.seen.lock().unwrap().push(Seen {
        method: method.clone(),
        path: path.clone(),
        real_token,
        sentinel_token,
    });

    match path.as_str() {
        "/api/auth/login" => {
            let value: serde_json::Value =
                serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
            if method != "POST"
                || value["username"] != state.expected.username
                || value["password"] != state.expected.password
            {
                send_response(
                    &mut socket,
                    "401 Unauthorized",
                    r#"{"success":false,"code":"BAD_PASSWORD"}"#,
                );
                return;
            }
            // Keep the login pending long enough for the smoke script to prove
            // that concurrent capabilities/session-status calls are responsive.
            std::thread::sleep(Duration::from_millis(2500));
            send_response(
                &mut socket,
                "200 OK",
                r#"{"success":false,"needs_otp":true}"#,
            );
        }
        "/api/auth/verify-otp" => {
            let value: serde_json::Value =
                serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
            if method != "POST"
                || value["username"] != state.expected.username
                || value["password"] != state.expected.password
                || value["otp"] != state.expected.otp
            {
                send_response(
                    &mut socket,
                    "401 Unauthorized",
                    r#"{"success":false,"code":"BAD_OTP"}"#,
                );
                return;
            }
            let body = format!(
                r#"{{"success":true,"needs_otp":false,"token":"{}","username":"{}","role":"owner","display_name":"Owner"}}"#,
                state.expected.token, state.expected.username
            );
            send_response(&mut socket, "200 OK", &body);
        }
        "/api/auth/me" => {
            if !real_token {
                send_response(
                    &mut socket,
                    "401 Unauthorized",
                    r#"{"success":false,"code":"UNAUTHORIZED"}"#,
                );
                return;
            }
            let body = format!(
                r#"{{"success":true,"data":{{"ok":true,"username":"{}","role":"owner","is_owner":true,"display_name":"Owner","avatar_url":"","email":""}}}}"#,
                state.expected.username
            );
            send_response(&mut socket, "200 OK", &body);
        }
        "/api/auth/device-status" => {
            send_response(
                &mut socket,
                "200 OK",
                r#"{"success":true,"trusted":false,"biometric_registered":false,"credential_count":0,"password_configured":true}"#,
            );
        }
        "/api/demo/config" => {
            send_response(
                &mut socket,
                "200 OK",
                r#"{"success":true,"data":{"enabled":false}}"#,
            );
        }
        "/api/auth/logout" => {
            if !real_token {
                send_response(
                    &mut socket,
                    "401 Unauthorized",
                    r#"{"success":false,"code":"UNAUTHORIZED"}"#,
                );
                return;
            }
            send_response(&mut socket, "200 OK", r#"{"success":true,"data":null}"#);
        }
        "/api/proxy/error" => {
            send_response(
                &mut socket,
                "422 Unprocessable Entity",
                r#"{"success":false,"code":"VALIDATION_TEST","token":"must-not-leak"}"#,
            );
        }
        "/api/proxy/binary" => {
            send_bytes(
                &mut socket,
                "200 OK",
                "application/octet-stream",
                &[0, 1, 2, 127, 128, 255, 10, 13],
            );
        }
        "/api/proxy/stream" => {
            send_bytes(
                &mut socket,
                "200 OK",
                "text/event-stream; charset=utf-8",
                b"data: still-open\n\n",
            );
        }
        "/api/proxy/oversized" => {
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                atlas_api::proxy::MAX_PROXY_RESPONSE_BYTES + 1
            );
            let _ = socket.write_all(headers.as_bytes());
        }
        "/api/proxy/offline" => {
            // Drop the connection without a response: the Rust proxy reports
            // desktop_proxy_unavailable and the WebView adapter marks offline.
        }
        _ => {
            send_response(&mut socket, "200 OK", r#"{"success":true,"data":[]}"#);
        }
    }
}

#[test]
fn real_frontend_login_otp_api_logout_uses_bridge_and_proxy() {
    if std::env::var("ATLAS_WEBVIEW_AUTH_SMOKE").ok().as_deref() != Some("1") {
        eprintln!("skipped: set ATLAS_WEBVIEW_AUTH_SMOKE=1 to launch a real WebView");
        return;
    }

    let expected = Expected {
        username: format!("desktop-smoke-{}", std::process::id()),
        password: format!("runtime-smoke-password-{}", std::process::id()),
        otp: format!("{:06}", 300_000 + (std::process::id() % 600_000)),
        token: format!("runtime-smoke-token-{}", std::process::id()),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(MockState {
        expected: expected.clone(),
        seen: Mutex::new(Vec::new()),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let server_stop = Arc::clone(&stop);
    let server_state = Arc::clone(&state);
    let server = std::thread::spawn(move || {
        while !server_stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let connection_state = Arc::clone(&server_state);
                    std::thread::spawn(move || handle_connection(stream, connection_state));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let mut child = Command::new(env!("CARGO_BIN_EXE_atlas-commerce-webview-host"))
        .arg("--dist")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("web-dist"))
        .arg("--server")
        .arg(format!("http://{address}"))
        .arg("--fingerprint")
        .arg(format!("smoke-fingerprint-{}", std::process::id()))
        .arg("--smoke-auth")
        .env("ATLAS_SMOKE_USERNAME", &expected.username)
        .env("ATLAS_SMOKE_PASSWORD", &expected.password)
        .env("ATLAS_SMOKE_OTP", &expected.otp)
        .env("ATLAS_SMOKE_TOKEN", &expected.token)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stdout = stdout;
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stderr = stderr;
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(70) {
            let _ = child.kill();
            let _ = child.wait();
            stop.store(true, Ordering::SeqCst);
            server.join().unwrap();
            panic!("real-frontend WebView smoke did not finish within 70 seconds");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let stdout = stdout_reader.join().unwrap();
    let stderr = stderr_reader.join().unwrap();
    let mut output_text = String::from_utf8_lossy(&stdout).into_owned();
    output_text.push_str(&String::from_utf8_lossy(&stderr));
    let redacted = output_text
        .replace(&expected.password, "[redacted-password]")
        .replace(&expected.otp, "[redacted-otp]")
        .replace(&expected.token, "[redacted-token]");
    assert!(
        status.success(),
        "real-frontend WebView smoke failed:\n{redacted}"
    );
    assert!(
        !output_text.contains(&expected.password),
        "password leaked to smoke stdout/stderr"
    );
    assert!(
        !output_text.contains(&expected.otp),
        "OTP leaked to smoke stdout/stderr"
    );
    assert!(
        !output_text.contains(&expected.token),
        "raw token leaked to smoke stdout/stderr"
    );
    #[cfg(target_os = "windows")]
    {
        assert!(
            output_text.contains("native shell created: visible=false tabs=0"),
            "native Rust toolbar was not created in the smoke window:\n{redacted}"
        );
        assert!(
            output_text.contains("native shell: visible=true tabs=1 path=/dashboard"),
            "native Rust toolbar did not follow login to the dashboard:\n{redacted}"
        );
    }

    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    let seen = state.seen.lock().unwrap().clone();
    let count = |method: &str, path: &str| {
        seen.iter()
            .filter(|entry| entry.method == method && entry.path == path)
            .count()
    };
    assert_eq!(
        count("POST", "/api/auth/login"),
        1,
        "login must originate from the bridge once"
    );
    assert_eq!(
        count("POST", "/api/auth/verify-otp"),
        1,
        "OTP must originate from the bridge once"
    );
    assert!(
        count("POST", "/api/auth/logout") >= 1,
        "frontend logout must reach the server"
    );
    assert!(
        seen.iter()
            .any(|entry| entry.method == "GET" && entry.path == "/api/auth/me" && entry.real_token),
        "authenticated frontend API must pass through the Rust proxy"
    );
    assert!(
        !seen.iter().any(|entry| entry.sentinel_token),
        "the non-secret JS session marker must never leave Rust"
    );
    assert!(
        seen.iter()
            .filter(|entry| entry.path == "/api/auth/logout")
            .all(|entry| entry.real_token),
        "logout proxy call must inject the real vault token"
    );
    assert!(
        count("GET", "/api/proxy/error") >= 2,
        "error status must be forwarded through both apiRequest and direct /api/*"
    );
    assert!(
        seen.iter()
            .all(|entry| entry.path != "/api/proxy/should-not-reach"),
        "oversized requests must be rejected before reaching the upstream server"
    );
}
