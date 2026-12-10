use crate::config::Config;
use crate::ddc::probe_display_info;
use crate::ha::probe_ha_entities;
use crate::log::{log, recent_logs};
use crate::tray::{TrayAction, TraySnapshot};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const UI_HTML: &str = include_str!("ui.html");

pub fn spawn_web_server(
    snapshot: Arc<Mutex<TraySnapshot>>,
    shared_cfg: Arc<Mutex<Config>>,
    action_tx: Sender<TrayAction>,
    stop: Arc<AtomicBool>,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:18123")
        .or_else(|_| TcpListener::bind("127.0.0.1:0"))
        .expect("Failed to bind local settings port");
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(18123);
    let _ = listener.set_nonblocking(true);
    log(&format!("Local settings panel listening at http://127.0.0.1:{}", port));

    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let snap = snapshot.clone();
                    let cfg = shared_cfg.clone();
                    let tx = action_tx.clone();
                    thread::spawn(move || handle_client(stream, snap, cfg, tx));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(80));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });

    port
}

pub fn open_ui_window(port: u16) {
    let url = format!("http://127.0.0.1:{}", port);
    #[cfg(windows)]
    {
        // 1. Prefer native Win11 WPF Fluent UI executable alongside auto-brightness.exe
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let native_ui = dir.join("AutoBrightnessUI.exe");
                if native_ui.exists() {
                    if Command::new(&native_ui)
                        .args(["--port", &port.to_string()])
                        .spawn()
                        .is_ok()
                    {
                        return;
                    }
                }
            }
        }
        // 2. Fallback to Edge --app or default browser if native UI exe is absent
        let edge_paths = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ];
        for p in &edge_paths {
            if std::path::Path::new(p).exists() {
                if Command::new(p)
                    .args([&format!("--app={}", url), "--window-size=920,700"])
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
        }
        let _ = Command::new("cmd").args(["/C", "start", "", &url]).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(&url).spawn();
    }
}

fn send_response(mut stream: TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        status,
        content_type,
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];

    let mut header_end = None;
    let mut content_len = 0usize;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                        for line in hdr_str.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(he) = header_end {
                    if buf.len() >= he + content_len {
                        break;
                    }
                }
                if buf.len() > 256 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let he = header_end?;
    let hdr_str = String::from_utf8_lossy(&buf[..he - 4]);
    let mut first = hdr_str.lines().next()?.split_whitespace();
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let body = String::from_utf8_lossy(&buf[he..buf.len().min(he + content_len)]).to_string();
    Some((method, path, body))
}

fn handle_client(
    mut stream: TcpStream,
    snapshot: Arc<Mutex<TraySnapshot>>,
    shared_cfg: Arc<Mutex<Config>>,
    action_tx: Sender<TrayAction>,
) {
    let Some((method, path, body)) = read_http_request(&mut stream) else {
        return;
    };

    match (method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            send_response(
                stream,
                "200 OK",
                "text/html; charset=utf-8",
                UI_HTML.as_bytes(),
            );
        }
        ("GET", "/api/status") => {
            let snap = snapshot.lock().unwrap().clone();
            let cfg = shared_cfg.lock().unwrap().clone();
            let display = probe_display_info();
            let payload = json!({
                "version": env!("CARGO_PKG_VERSION"),
                "platform": std::env::consts::OS,
                "ha_connected": snap.ha_connected,
                "lux": snap.lux,
                "ceiling_on": snap.ceiling_on,
                "ceiling_pct": snap.ceiling_pct,
                "occupancy": snap.occupancy,
                "screen_brightness": snap.screen_brightness,
                "target_brightness": snap.target_brightness,
                "is_away_dimmed": snap.is_away_dimmed,
                "paused_by_manual": snap.paused_by_manual,
                "learned_count": snap.learned_count,
                "display": display,
                "config": cfg,
                "logs": recent_logs(),
            });
            send_response(
                stream,
                "200 OK",
                "application/json; charset=utf-8",
                payload.to_string().as_bytes(),
            );
        }
        ("POST", "/api/probe-ha") => {
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let url = v.get("ha_url").and_then(|x| x.as_str()).unwrap_or("");
            let token = v.get("ha_token").and_then(|x| x.as_str()).unwrap_or("");
            let res = probe_ha_entities(url, token);
            let body_json = serde_json::to_string(&res).unwrap_or_else(|_| "{}".to_string());
            send_response(
                stream,
                "200 OK",
                "application/json; charset=utf-8",
                body_json.as_bytes(),
            );
        }
        ("POST", "/api/config") => {
            match serde_json::from_str::<Config>(&body) {
                Ok(new_cfg) => {
                    let _ = action_tx.send(TrayAction::ApplyConfig(Box::new(new_cfg)));
                    send_response(
                        stream,
                        "200 OK",
                        "application/json; charset=utf-8",
                        br#"{"ok":true}"#,
                    );
                }
                Err(e) => {
                    let err = json!({"ok": false, "error": e.to_string()}).to_string();
                    send_response(
                        stream,
                        "400 Bad Request",
                        "application/json; charset=utf-8",
                        err.as_bytes(),
                    );
                }
            }
        }
        ("POST", "/api/action") => {
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let kind = v.get("action").and_then(|x| x.as_str()).unwrap_or("");
            let ok = match kind {
                "learn_now" => action_tx.send(TrayAction::LearnNow).is_ok(),
                "reset_curve" => action_tx.send(TrayAction::ResetCurve).is_ok(),
                "set_brightness" => {
                    if let Some(val) = v.get("value").and_then(|x| x.as_u64()) {
                        action_tx
                            .send(TrayAction::SetManualBrightness(val.min(100) as u32))
                            .is_ok()
                    } else {
                        false
                    }
                }
                _ => false,
            };
            let resp = json!({ "ok": ok }).to_string();
            send_response(
                stream,
                "200 OK",
                "application/json; charset=utf-8",
                resp.as_bytes(),
            );
        }
        _ => {
            send_response(stream, "404 Not Found", "text/plain", b"Not Found");
        }
    }
}
