#![cfg(any(target_os = "windows", target_os = "macos"))]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn read_request(socket: &mut std::net::TcpStream) -> String {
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

#[test]
fn mounted_bundle_auth_round_trip_uses_async_bridge_and_memory_vault() {
    if std::env::var("ATLAS_WEBVIEW_AUTH_SMOKE").ok().as_deref() != Some("1") {
        eprintln!("skipped: set ATLAS_WEBVIEW_AUTH_SMOKE=1 to launch a real WebView");
        return;
    }

    let username = format!("desktop-smoke-{}", std::process::id());
    let password = format!("runtime-smoke-password-{}", std::process::id());
    let otp = format!("{:06}", 300_000 + (std::process::id() % 600_000));
    let token = format!("runtime-smoke-token-{}", std::process::id());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server_username = username.clone();
    let server_password = password.clone();
    let server_otp = otp.clone();
    let server_token = token.clone();
    let server = std::thread::spawn(move || {
        for step in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            let (headers, body) = request.split_once("\r\n\r\n").unwrap();
            let normalized = headers.to_ascii_lowercase();
            let payload: serde_json::Value = serde_json::from_str(body).unwrap();
            let response = if step == 0 {
                if !normalized.starts_with("post /api/auth/login ") {
                    panic!("expected the login endpoint");
                }
                if payload["username"] != server_username || payload["password"] != server_password
                {
                    panic!("login mock received unexpected credentials");
                }
                std::thread::sleep(Duration::from_millis(2500));
                r#"{"success":false,"needs_otp":true}"#.to_owned()
            } else {
                if !normalized.starts_with("post /api/auth/verify-otp ") {
                    panic!("expected the OTP verification endpoint");
                }
                if payload["username"] != server_username
                    || payload["password"] != server_password
                    || payload["otp"] != server_otp
                {
                    panic!("OTP mock received unexpected credentials");
                }
                format!(
                    r#"{{"success":true,"needs_otp":false,"token":"{server_token}","username":"{server_username}","role":"owner","display_name":"Owner"}}"#
                )
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            );
            socket.write_all(reply.as_bytes()).unwrap();
        }
    });

    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("web-dist");
    let output = Command::new(env!("CARGO_BIN_EXE_atlas-commerce-webview-host"))
        .arg("--dist")
        .arg(&dist)
        .arg("--server")
        .arg(format!("http://{address}"))
        .arg("--fingerprint")
        .arg(format!("smoke-fingerprint-{}", std::process::id()))
        .arg("--smoke-auth")
        .env("ATLAS_SMOKE_USERNAME", &username)
        .env("ATLAS_SMOKE_PASSWORD", &password)
        .env("ATLAS_SMOKE_OTP", &otp)
        .env("ATLAS_SMOKE_TOKEN", &token)
        .output()
        .unwrap();

    let mut output_text = String::from_utf8_lossy(&output.stdout).into_owned();
    output_text.push_str(&String::from_utf8_lossy(&output.stderr));
    let redacted = output_text
        .replace(&password, "[redacted-password]")
        .replace(&otp, "[redacted-otp]")
        .replace(&token, "[redacted-token]");
    assert!(
        output.status.success(),
        "WebView auth smoke failed:\n{redacted}"
    );
    assert!(
        !output_text.contains(&password),
        "password leaked to smoke stdout/stderr"
    );
    assert!(
        !output_text.contains(&otp),
        "OTP leaked to smoke stdout/stderr"
    );
    assert!(
        !output_text.contains(&token),
        "raw token leaked to smoke stdout/stderr"
    );
    server.join().unwrap();
}
