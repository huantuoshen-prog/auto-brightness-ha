use crate::log::log;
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
}

pub struct HaConfig {
    pub url: String,
    pub token: String,
    pub lux_entity: String,
    pub light_entity: String,
    pub occupancy_entity: String,
}

fn parse_entity(
    entity_id: &str,
    state_obj: &Value,
    cfg: &HaConfig,
    tx: &Sender<HaEvent>,
) {
    let state_str = state_obj.get("state").and_then(|v| v.as_str()).unwrap_or("");
    if entity_id == cfg.lux_entity {
        if let Ok(val) = state_str.parse::<f64>() {
            let _ = tx.send(HaEvent::Lux(val));
        }
    } else if entity_id == cfg.light_entity {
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
    } else if entity_id == cfg.occupancy_entity {
        if state_str == "on" || state_str == "off" {
            let _ = tx.send(HaEvent::Occupancy(state_str == "on"));
        }
    }
}

pub fn spawn_ha_worker(
    cfg: HaConfig,
    tx: Sender<HaEvent>,
    cmd_rx: Receiver<HaCommand>,
    stop: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut backoff_secs = 2u64;
        while !stop.load(Ordering::Relaxed) {
            log(&format!("Connecting to HA: {}", cfg.url));
            match connect(cfg.url.as_str()) {
                Ok((mut ws, _)) => {
                    // Short read timeout so outbound commands are flushed promptly (<200ms)
                    if let tungstenite::stream::MaybeTlsStream::Plain(ref tcp) = ws.get_ref() {
                        let _ = tcp.set_read_timeout(Some(Duration::from_millis(200)));
                    }

                    // 1. Expect auth_required
                    let _ = ws.read();
                    // 2. Send auth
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

                    // 3. Check auth_ok (allow a few 200ms reads)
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
                        thread::sleep(Duration::from_secs(15));
                        continue;
                    }

                    log("HA WebSocket authenticated");
                    backoff_secs = 2;
                    let _ = tx.send(HaEvent::Connected);

                    // 4. Request initial states + subscribe state_changed
                    let _ = ws.send(Message::Text(
                        json!({"id": 1, "type": "get_states"}).to_string(),
                    ));
                    let _ = ws.send(Message::Text(
                        json!({"id": 2, "type": "subscribe_events", "event_type": "state_changed"})
                            .to_string(),
                    ));

                    let mut next_id = 10u64;
                    let mut last_ping = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        // Drain outbound HA service commands first
                        while let Ok(cmd) = cmd_rx.try_recv() {
                            match cmd {
                                HaCommand::SetCeilingBrightness(pct) => {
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
                                        break;
                                    }
                                }
                            }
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
            thread::sleep(Duration::from_secs(backoff_secs));
            backoff_secs = (backoff_secs * 2).min(30);
        }
    });
}
