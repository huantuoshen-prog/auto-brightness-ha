use crate::log::log;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::{connect, Message};

#[derive(Debug, Clone)]
pub enum HaEvent {
    Connected,
    Disconnected,
    Lux(f64),
    CeilingLight { on: bool, brightness_pct: u32 },
    Occupancy(bool),
}

#[derive(Debug, Clone)]
pub enum HaCommand {
    SetCeilingBrightness(u32),
    Reconnect(HaConfig),
}

#[derive(Debug, Clone)]
pub struct HaConfig {
    pub url: String,
    pub token: String,
    pub lux_entity: String,
    pub light_entity: String,
    pub occupancy_entity: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntityOption {
    pub entity_id: String,
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub error: Option<String>,
    pub lux_entities: Vec<EntityOption>,
    pub light_entities: Vec<EntityOption>,
    pub occupancy_entities: Vec<EntityOption>,
}

/// One-shot WebSocket probe to verify HA credentials and auto-discover relevant entities.
pub fn probe_ha_entities(url: &str, token: &str) -> ProbeResult {
    let empty = |err: String| ProbeResult {
        ok: false,
        error: Some(err),
        lux_entities: Vec::new(),
        light_entities: Vec::new(),
        occupancy_entities: Vec::new(),
    };

    let Ok((mut ws, _)) = connect(url) else {
        return empty("无法连接到 Home Assistant，请检查 WebSocket 地址和网络".to_string());
    };
    if let tungstenite::stream::MaybeTlsStream::Plain(ref tcp) = ws.get_ref() {
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(6)));
    }

    let _ = ws.read(); // auth_required
    if ws
        .send(Message::Text(
            json!({ "type": "auth", "access_token": token }).to_string(),
        ))
        .is_err()
    {
        return empty("发送认证请求失败".to_string());
    }

    let authed = match ws.read() {
        Ok(Message::Text(t)) => {
            let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
            v.get("type").and_then(|x| x.as_str()) == Some("auth_ok")
        }
        _ => false,
    };
    if !authed {
        return empty("HA 认证失败，请检查长期访问令牌是否正确".to_string());
    }

    if ws
        .send(Message::Text(json!({ "id": 1, "type": "get_states" }).to_string()))
        .is_err()
    {
        return empty("拉取设备列表失败".to_string());
    }

    let mut lux_entities = Vec::new();
    let mut light_entities = Vec::new();
    let mut occupancy_entities = Vec::new();

    if let Ok(Message::Text(txt)) = ws.read() {
        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
            if let Some(arr) = v.get("result").and_then(|x| x.as_array()) {
                for item in arr {
                    let eid = item.get("entity_id").and_then(|x| x.as_str()).unwrap_or("");
                    let state = item.get("state").and_then(|x| x.as_str()).unwrap_or("");
                    let attrs = item.get("attributes");
                    let name = attrs
                        .and_then(|a| a.get("friendly_name"))
                        .and_then(|x| x.as_str())
                        .unwrap_or(eid)
                        .to_string();
                    let dc = attrs
                        .and_then(|a| a.get("device_class"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    let unit = attrs
                        .and_then(|a| a.get("unit_of_measurement"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("");

                    let opt = EntityOption {
                        entity_id: eid.to_string(),
                        name,
                        state: state.to_string(),
                    };

                    if eid.starts_with("sensor.")
                        && (dc == "illuminance"
                            || unit.eq_ignore_ascii_case("lx")
                            || unit.eq_ignore_ascii_case("lux")
                            || eid.contains("illumin"))
                    {
                        lux_entities.push(opt);
                    } else if eid.starts_with("light.") {
                        light_entities.push(opt);
                    } else if eid.starts_with("binary_sensor.")
                        && (dc == "occupancy"
                            || dc == "presence"
                            || dc == "motion"
                            || eid.contains("occupancy")
                            || eid.contains("presence"))
                    {
                        occupancy_entities.push(opt);
                    }
                }
            }
        }
    }
    let _ = ws.close(None);

    ProbeResult {
        ok: true,
        error: None,
        lux_entities,
        light_entities,
        occupancy_entities,
    }
}

fn parse_entity(entity_id: &str, state_obj: &Value, cfg: &HaConfig, tx: &Sender<HaEvent>) {
    let state_str = state_obj.get("state").and_then(|v| v.as_str()).unwrap_or("");
    if !cfg.lux_entity.is_empty() && entity_id == cfg.lux_entity {
        if let Ok(val) = state_str.parse::<f64>() {
            let _ = tx.send(HaEvent::Lux(val));
        }
    } else if !cfg.light_entity.is_empty() && entity_id == cfg.light_entity {
        let on = state_str == "on";
        let b255 = state_obj
            .get("attributes")
            .and_then(|a| a.get("brightness"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let pct = if on {
            ((b255 / 255.0) * 100.0).round().clamp(1.0, 100.0) as u32
        } else {
            0
        };
        let _ = tx.send(HaEvent::CeilingLight {
            on,
            brightness_pct: pct,
        });
    } else if !cfg.occupancy_entity.is_empty() && entity_id == cfg.occupancy_entity {
        if state_str == "on" || state_str == "off" {
            let _ = tx.send(HaEvent::Occupancy(state_str == "on"));
        }
    }
}

pub fn spawn_ha_worker(
    mut cfg: HaConfig,
    tx: Sender<HaEvent>,
    cmd_rx: Receiver<HaCommand>,
    stop: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut backoff_secs = 2u64;
        while !stop.load(Ordering::Relaxed) {
            // Check if a new config arrived while waiting
            while let Ok(cmd) = cmd_rx.try_recv() {
                if let HaCommand::Reconnect(new_cfg) = cmd {
                    cfg = new_cfg;
                    backoff_secs = 2;
                }
            }

            if cfg.token.trim().is_empty() || cfg.url.trim().is_empty() {
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            log(&format!("Connecting to HA: {}", cfg.url));
            match connect(cfg.url.as_str()) {
                Ok((mut ws, _)) => {
                    if let tungstenite::stream::MaybeTlsStream::Plain(ref tcp) = ws.get_ref() {
                        let _ = tcp.set_read_timeout(Some(Duration::from_millis(200)));
                    }

                    let _ = ws.read();
                    let auth_msg = json!({
                        "type": "auth",
                        "access_token": cfg.token
                    });
                    if ws.send(Message::Text(auth_msg.to_string())).is_err() {
                        let _ = tx.send(HaEvent::Disconnected);
                        thread::sleep(Duration::from_secs(backoff_secs));
                        backoff_secs = (backoff_secs * 2).min(30);
                        continue;
                    }

                    let mut authed = false;
                    for _ in 0..25 {
                        match ws.read() {
                            Ok(Message::Text(t)) => {
                                let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
                                authed = v.get("type").and_then(|x| x.as_str()) == Some("auth_ok");
                                break;
                            }
                            Err(tungstenite::Error::Io(ref e))
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut =>
                            {
                                continue;
                            }
                            _ => break,
                        }
                    }

                    if !authed {
                        log("HA authentication failed; check ha_token in config.json");
                        let _ = tx.send(HaEvent::Disconnected);
                        for _ in 0..30 {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            if let Ok(HaCommand::Reconnect(new_cfg)) = cmd_rx.try_recv() {
                                cfg = new_cfg;
                                break;
                            }
                            thread::sleep(Duration::from_millis(500));
                        }
                        continue;
                    }

                    log("HA WebSocket authenticated");
                    backoff_secs = 2;
                    let _ = tx.send(HaEvent::Connected);

                    let _ = ws.send(Message::Text(
                        json!({"id": 1, "type": "get_states"}).to_string(),
                    ));
                    let _ = ws.send(Message::Text(
                        json!({"id": 2, "type": "subscribe_events", "event_type": "state_changed"})
                            .to_string(),
                    ));

                    let mut next_id = 10u64;
                    let mut last_ping = Instant::now();
                    let mut reconnect_now = false;

                    while !stop.load(Ordering::Relaxed) && !reconnect_now {
                        while let Ok(cmd) = cmd_rx.try_recv() {
                            match cmd {
                                HaCommand::SetCeilingBrightness(pct) => {
                                    if !cfg.light_entity.is_empty() {
                                        next_id += 1;
                                        let pct = pct.clamp(1, 100);
                                        let payload = json!({
                                            "id": next_id,
                                            "type": "call_service",
                                            "domain": "light",
                                            "service": "turn_on",
                                            "target": { "entity_id": cfg.light_entity },
                                            "service_data": { "brightness_pct": pct }
                                        });
                                        log(&format!("HA call_service: ceiling_light -> {}%", pct));
                                        if ws.send(Message::Text(payload.to_string())).is_err() {
                                            reconnect_now = true;
                                            break;
                                        }
                                    }
                                }
                                HaCommand::Reconnect(new_cfg) => {
                                    cfg = new_cfg;
                                    backoff_secs = 2;
                                    reconnect_now = true;
                                    log("HA config updated; reconnecting...");
                                    break;
                                }
                            }
                        }
                        if reconnect_now {
                            let _ = ws.close(None);
                            break;
                        }

                        match ws.read() {
                            Ok(Message::Text(txt)) => {
                                if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                                    let msg_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
                                    if msg_type == "result" && v.get("id").and_then(|x| x.as_u64()) == Some(1) {
                                        if let Some(arr) = v.get("result").and_then(|x| x.as_array()) {
                                            for item in arr {
                                                if let Some(eid) = item.get("entity_id").and_then(|x| x.as_str()) {
                                                    parse_entity(eid, item, &cfg, &tx);
                                                }
                                            }
                                        }
                                    } else if msg_type == "event" {
                                        if let Some(data) = v.get("event").and_then(|e| e.get("data")) {
                                            let eid = data.get("entity_id").and_then(|x| x.as_str()).unwrap_or("");
                                            if let Some(new_state) = data.get("new_state") {
                                                parse_entity(eid, new_state, &cfg, &tx);
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(Message::Ping(p)) => {
                                let _ = ws.send(Message::Pong(p));
                            }
                            Ok(Message::Close(_)) => {
                                log("HA WebSocket closed by server");
                                break;
                            }
                            Err(tungstenite::Error::Io(ref e))
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut =>
                            {
                                if last_ping.elapsed() >= Duration::from_secs(30) {
                                    last_ping = Instant::now();
                                    next_id += 1;
                                    if ws
                                        .send(Message::Text(
                                            json!({"id": next_id, "type": "ping"}).to_string(),
                                        ))
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                            Err(e) => {
                                log(&format!("HA WebSocket error: {}", e));
                                break;
                            }
                            _ => {}
                        }
                    }

                    let _ = tx.send(HaEvent::Disconnected);
                }
                Err(e) => {
                    log(&format!("HA connect error: {}", e));
                    let _ = tx.send(HaEvent::Disconnected);
                }
            }

            if stop.load(Ordering::Relaxed) {
                break;
            }
            for _ in 0..(backoff_secs * 2) {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(HaCommand::Reconnect(new_cfg)) = cmd_rx.try_recv() {
                    cfg = new_cfg;
                    backoff_secs = 2;
                    break;
                }
                thread::sleep(Duration::from_millis(500));
            }
            backoff_secs = (backoff_secs * 2).min(30);
        }
    });
}
