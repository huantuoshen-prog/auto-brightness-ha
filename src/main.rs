#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod curve;
mod ddc;
mod ha;
mod log;
mod tray;
mod web;

use config::Config;
use ha::{spawn_ha_worker, HaCommand, HaConfig, HaEvent};
use log::log;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tray::{notify_tooltip_refresh, run_tray_loop, TrayAction, TraySnapshot};
use web::{open_ui_window, spawn_web_server};

#[cfg(windows)]
fn acquire_single_instance_guard() -> Option<usize> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = OsStr::new("Local\\AutoBrightnessSingleInstanceMutex")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(h as usize)
    }
}

#[cfg(not(windows))]
fn acquire_single_instance_guard() -> Option<usize> {
    Some(1)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let wants_ui = args.iter().any(|a| a == "--ui" || a == "-u");

    let Some(_instance_guard) = acquire_single_instance_guard() else {
        // Already running: if user explicitly launched again, open the existing local settings UI
        open_ui_window(18123);
        return;
    };

    let cfg = Config::load_or_create();
    let needs_onboarding = cfg.ha_token.trim().is_empty();
    log(&format!("AutoBrightness v{} starting", env!("CARGO_PKG_VERSION")));

    let stop = Arc::new(AtomicBool::new(false));
    let snapshot = Arc::new(Mutex::new(TraySnapshot {
        enabled: cfg.enabled,
        learning_enabled: cfg.learning_enabled,
        bidirectional_enabled: cfg.bidirectional_enabled,
        away_dim_enabled: cfg.away_dim_enabled,
        ..Default::default()
    }));
    let shared_cfg = Arc::new(Mutex::new(cfg.clone()));

    let (ha_tx, ha_rx) = mpsc::channel::<HaEvent>();
    let (ha_cmd_tx, ha_cmd_rx) = mpsc::channel::<HaCommand>();
    let (action_tx, action_rx) = mpsc::channel::<TrayAction>();

    let web_port = spawn_web_server(
        snapshot.clone(),
        shared_cfg.clone(),
        action_tx.clone(),
        stop.clone(),
    );

    if needs_onboarding || wants_ui {
        open_ui_window(web_port);
    }

    spawn_ha_worker(
        HaConfig {
            url: cfg.ha_url.clone(),
            token: cfg.ha_token.clone(),
            lux_entity: cfg.lux_entity.clone(),
            light_entity: cfg.light_entity.clone(),
            occupancy_entity: cfg.occupancy_entity.clone(),
        },
        ha_tx,
        ha_cmd_rx,
        stop.clone(),
    );

    let ctrl_stop = stop.clone();
    let ctrl_snap = snapshot.clone();
    let ctrl_shared_cfg = shared_cfg.clone();

    thread::spawn(move || {
        let mut cfg = cfg;
        let mut ha_connected = false;
        let mut current_lux: Option<f64> = None;
        let mut ceiling_on: Option<bool> = None;
        let mut ceiling_pct: u32 = 0;
        let mut occupancy: Option<bool> = None;
        let mut away_since: Option<Instant> = None;
        let mut is_away_dimmed = false;

        let mut hw_brightness: Option<u32> = ddc::get_brightness();
        let mut expected_brightness: Option<u32> = hw_brightness;
        let mut fade_target: Option<u32> = None;
        let mut fade_fail_count: u32 = 0;
        let mut last_fade_step = Instant::now();
        let mut post_fade_verify_until: Option<Instant> = None;

        let mut manual_candidate: Option<(u32, Instant)> = None;
        let mut manual_pause_until: Option<Instant> = None;
        let mut ignore_lux_until: Option<Instant> = None;
        let mut last_hw_poll = Instant::now() - Duration::from_secs(5);
        let mut last_loop_at = Instant::now();
        let mut ddc_was_offline = false;
        let mut system_just_resumed = false;
        let mut learned_count: usize = 0;

        {
            let mut s = ctrl_snap.lock().unwrap();
            s.screen_brightness = hw_brightness;
        }
        notify_tooltip_refresh();

        while !ctrl_stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now.duration_since(last_loop_at) >= Duration::from_secs(5) {
                system_just_resumed = true;
                manual_candidate = None;
                fade_target = None;
                log("System sleep/resume detected; resetting DDC baseline");
            }
            last_loop_at = now;
            let mut need_recompute = false;
            let mut need_tip = false;
            let mut sync_shared_cfg = false;

            // 1. Drain tray & web actions
            while let Ok(act) = action_rx.try_recv() {
                match act {
                    TrayAction::OpenSettings => {
                        open_ui_window(web_port);
                    }
                    TrayAction::ToggleEnabled => {
                        cfg.enabled = !cfg.enabled;
                        manual_pause_until = None;
                        let _ = cfg.save();
                        sync_shared_cfg = true;
                        log(&format!("Auto brightness enabled={}", cfg.enabled));
                        need_recompute = true;
                        need_tip = true;
                    }
                    TrayAction::ToggleLearning => {
                        cfg.learning_enabled = !cfg.learning_enabled;
                        let _ = cfg.save();
                        sync_shared_cfg = true;
                        log(&format!("Human-in-the-loop learning={}", cfg.learning_enabled));
                        need_tip = true;
                    }
                    TrayAction::ToggleBidirectional => {
                        cfg.bidirectional_enabled = !cfg.bidirectional_enabled;
                        let _ = cfg.save();
                        sync_shared_cfg = true;
                        log(&format!(
                            "Bidirectional ceiling-light sync={}",
                            cfg.bidirectional_enabled
                        ));
                        need_tip = true;
                    }
                    TrayAction::ToggleAwayDim => {
                        cfg.away_dim_enabled = !cfg.away_dim_enabled;
                        if !cfg.away_dim_enabled && is_away_dimmed {
                            is_away_dimmed = false;
                            need_recompute = true;
                        }
                        let _ = cfg.save();
                        sync_shared_cfg = true;
                        log(&format!("Away dim enabled={}", cfg.away_dim_enabled));
                        need_tip = true;
                    }
                    TrayAction::LearnNow => {
                        if let (Some(lux), Some(cur)) = (current_lux, ddc::get_brightness()) {
                            hw_brightness = Some(cur);
                            expected_brightness = Some(cur);
                            fade_target = None;
                            curve::learn(&mut cfg.curve, lux, cur);
                            learned_count += 1;
                            let _ = cfg.save();
                            sync_shared_cfg = true;
                            log(&format!("Manual learn-now: lux={:.1} -> screen={}%", lux, cur));
                            need_tip = true;
                        }
                    }
                    TrayAction::ResetCurve => {
                        cfg.curve = Config::default_curve();
                        let _ = cfg.save();
                        sync_shared_cfg = true;
                        log("Curve reset to defaults");
                        need_recompute = true;
                        need_tip = true;
                    }
                    TrayAction::ApplyConfig(new_cfg) => {
                        let ha_changed = cfg.ha_url != new_cfg.ha_url
                            || cfg.ha_token != new_cfg.ha_token
                            || cfg.lux_entity != new_cfg.lux_entity
                            || cfg.light_entity != new_cfg.light_entity
                            || cfg.occupancy_entity != new_cfg.occupancy_entity;
                        cfg = *new_cfg;
                        let _ = cfg.save();
                        sync_shared_cfg = true;
                        log("Applied updated config from settings panel");
                        if ha_changed {
                            let _ = ha_cmd_tx.send(HaCommand::Reconnect(HaConfig {
                                url: cfg.ha_url.clone(),
                                token: cfg.ha_token.clone(),
                                lux_entity: cfg.lux_entity.clone(),
                                light_entity: cfg.light_entity.clone(),
                                occupancy_entity: cfg.occupancy_entity.clone(),
                            }));
                        }
                        need_recompute = true;
                        need_tip = true;
                    }
                    TrayAction::SetManualBrightness(val) => {
                        let val = val.min(100);
                        fade_target = None;
                        if ddc::set_brightness(val) {
                            hw_brightness = Some(val);
                            // Trigger normal manual-override detection pipeline
                            manual_candidate = Some((val, now));
                            need_tip = true;
                        }
                    }
                    TrayAction::Exit => {
                        ctrl_stop.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }

            if ctrl_stop.load(Ordering::Relaxed) {
                break;
            }

            // 2. Drain HA events
            while let Ok(ev) = ha_rx.try_recv() {
                match ev {
                    HaEvent::Connected => {
                        ha_connected = true;
                        need_recompute = true;
                        need_tip = true;
                    }
                    HaEvent::Disconnected => {
                        ha_connected = false;
                        need_tip = true;
                    }
                    HaEvent::Lux(v) => {
                        let changed = current_lux.map(|old| (old - v).abs() >= 1.0).unwrap_or(true);
                        current_lux = Some(v);
                        if changed {
                            log(&format!("HA lux={:.1}", v));
                            need_recompute = true;
                            need_tip = true;
                        }
                    }
                    HaEvent::CeilingLight { on, brightness_pct } => {
                        let prev_on = ceiling_on;
                        let prev_pct = ceiling_pct;
                        ceiling_on = Some(on);
                        ceiling_pct = brightness_pct;
                        if prev_on != Some(on) || prev_pct.abs_diff(brightness_pct) >= 10 {
                            log(&format!(
                                "HA ceiling_light on={} pct={}%",
                                on, brightness_pct
                            ));
                            need_tip = true;
                        }
                    }
                    HaEvent::Occupancy(occ) => {
                        let prev = occupancy;
                        occupancy = Some(occ);
                        if occ {
                            away_since = None;
                            if is_away_dimmed {
                                is_away_dimmed = false;
                                log("Occupancy returned: restoring brightness");
                                need_recompute = true;
                                need_tip = true;
                            }
                        } else if prev != Some(false) {
                            away_since = Some(now);
                            log("Occupancy cleared: away timer started");
                        }
                        if prev != Some(occ) {
                            need_tip = true;
                        }
                    }
                }
            }

            // 3. Check away-dim timer
            if cfg.enabled && cfg.away_dim_enabled && !is_away_dimmed {
                if let Some(since) = away_since {
                    if now.duration_since(since) >= Duration::from_secs(cfg.away_delay_secs) {
                        is_away_dimmed = true;
                        fade_target = Some(cfg.away_brightness);
                        log(&format!(
                            "Away timeout reached -> dimming to {}%",
                            cfg.away_brightness
                        ));
                        need_tip = true;
                    }
                }
            }

            // 4. Poll hardware brightness every 1.5s when not actively fading
            if fade_target.is_none()
                && now.duration_since(last_hw_poll) >= Duration::from_millis(1500)
            {
                last_hw_poll = now;
                if let Some(cur) = ddc::get_brightness() {
                    if ddc_was_offline || system_just_resumed {
                        ddc_was_offline = false;
                        system_just_resumed = false;
                        hw_brightness = Some(cur);
                        expected_brightness = Some(cur);
                        manual_candidate = None;
                        post_fade_verify_until = None;
                        need_recompute = true;
                        need_tip = true;
                        log(&format!(
                            "Display DDC/CI back online (hw={}%), re-syncing auto brightness",
                            cur
                        ));
                    } else {
                        if hw_brightness != Some(cur) {
                            hw_brightness = Some(cur);
                            need_tip = true;
                        }
                        if let Some(exp) = expected_brightness {
                            if cur.abs_diff(exp) >= 2 {
                                if post_fade_verify_until.map(|u| now < u).unwrap_or(false) {
                                    post_fade_verify_until = None;
                                    let _ = ddc::set_brightness(exp);
                                    log(&format!(
                                        "DDC/CI post-fade verify mismatch (expected={}%, actual={}%), re-applying {}%",
                                        exp, cur, exp
                                    ));
                                } else {
                                    match manual_candidate {
                                        Some((val, _)) if val == cur => {}
                                        _ => {
                                            manual_candidate = Some((cur, now));
                                            log(&format!(
                                                "Detected manual brightness change: expected={}% actual={}%",
                                                exp, cur
                                            ));
                                        }
                                    }
                                }
                            } else {
                                post_fade_verify_until = None;
                                manual_candidate = None;
                            }
                        } else {
                            expected_brightness = Some(cur);
                        }
                    }
                } else {
                    if !ddc_was_offline {
                        ddc_was_offline = true;
                        manual_candidate = None;
                        log("Display DDC/CI offline (screen off / asleep)");
                    }
                }
            }

            // 5. Commit bidirectional sync & human-in-the-loop learning once manual brightness settles
            if let Some((user_b, since)) = manual_candidate {
                if now.duration_since(since) >= Duration::from_secs(cfg.learn_settle_secs) {
                    manual_candidate = None;
                    expected_brightness = Some(user_b);
                    is_away_dimmed = false;

                    let mut adjusted_ceiling = false;
                    if cfg.enabled && cfg.bidirectional_enabled {
                        let can_control_light =
                            ceiling_on == Some(true) || cfg.bidirectional_allow_turn_on;
                        if let (true, Some(lux)) = (can_control_light, current_lux) {
                            let pred = curve::predict(
                                &cfg.curve,
                                lux,
                                cfg.min_brightness,
                                cfg.max_brightness,
                            );
                            if user_b.abs_diff(pred) > cfg.bidirectional_threshold {
                                let desired_lux = curve::inverse_predict_lux(&cfg.curve, user_b);
                                let mut target_light_pct: Option<u32> = None;

                                if desired_lux > lux * 1.25 + 8.0 && ceiling_pct < 100 {
                                    let boost = ((desired_lux - lux) / 2.2)
                                        .clamp(8.0, 100.0)
                                        .round() as u32;
                                    let next_pct =
                                        (ceiling_pct.saturating_add(boost)).clamp(1, 100);
                                    if next_pct > ceiling_pct {
                                        target_light_pct = Some(next_pct);
                                    }
                                } else if desired_lux < lux * 0.75 - 8.0
                                    && ceiling_on == Some(true)
                                    && ceiling_pct > 1
                                {
                                    let drop = ((lux - desired_lux) / 2.5)
                                        .clamp(8.0, 99.0)
                                        .round() as u32;
                                    let next_pct = ceiling_pct.saturating_sub(drop).max(1);
                                    if next_pct < ceiling_pct {
                                        target_light_pct = Some(next_pct);
                                    }
                                }

                                if let Some(next_pct) = target_light_pct {
                                    let _ = ha_cmd_tx.send(HaCommand::SetCeilingBrightness(next_pct));
                                    ignore_lux_until = Some(
                                        now + Duration::from_secs(cfg.bidirectional_cooldown_secs),
                                    );
                                    adjusted_ceiling = true;
                                    log(&format!(
                                        "Bidirectional sync: screen={}% (pred={}%, desired ~{:.0}lx vs {:.0}lx) -> ceiling {}% -> {}% ({}s cooldown)",
                                        user_b, pred, desired_lux, lux, ceiling_pct, next_pct, cfg.bidirectional_cooldown_secs
                                    ));
                                }
                            }
                        }
                    }

                    if adjusted_ceiling {
                        manual_pause_until =
                            Some(now + Duration::from_secs(cfg.manual_pause_secs));
                        log(&format!(
                            "Bidirectional sync applied; pausing auto-adjust for {}s to keep manual screen brightness",
                            cfg.manual_pause_secs
                        ));
                    } else if cfg.learning_enabled {
                        if let Some(lux) = current_lux {
                            curve::learn(&mut cfg.curve, lux, user_b);
                            learned_count += 1;
                            let _ = cfg.save();
                            sync_shared_cfg = true;
                            log(&format!(
                                "Learned user preference: lux={:.1} -> screen={}% (curve points={})",
                                lux,
                                user_b,
                                cfg.curve.len()
                            ));
                        }
                    } else {
                        manual_pause_until =
                            Some(now + Duration::from_secs(cfg.manual_pause_secs));
                        log(&format!(
                            "Manual override respected; pausing auto-adjust for {}s",
                            cfg.manual_pause_secs
                        ));
                    }
                    need_tip = true;
                }
            }

            let in_bidir_cooldown = match ignore_lux_until {
                Some(until) if now < until => true,
                Some(_) => {
                    ignore_lux_until = None;
                    need_recompute = true;
                    need_tip = true;
                    false
                }
                None => false,
            };

            let paused_by_manual = match manual_pause_until {
                Some(until) if now < until => true,
                Some(_) => {
                    manual_pause_until = None;
                    need_recompute = true;
                    need_tip = true;
                    false
                }
                None => false,
            };

            // 6. Compute target brightness when needed
            if need_recompute
                && cfg.enabled
                && !is_away_dimmed
                && !paused_by_manual
                && !in_bidir_cooldown
                && manual_candidate.is_none()
            {
                if let Some(lux) = current_lux {
                    let pred =
                        curve::predict(&cfg.curve, lux, cfg.min_brightness, cfg.max_brightness);
                    let cur = hw_brightness.or(expected_brightness).unwrap_or(pred);
                    if cur.abs_diff(pred) >= cfg.min_delta_brightness {
                        fade_target = Some(pred);
                        log(&format!(
                            "Auto target: lux={:.1} -> {}% (from {}%)",
                            lux, pred, cur
                        ));
                    }
                }
            }

            // 7. Smooth fade step
            if let Some(target) = fade_target {
                if now.duration_since(last_fade_step) >= Duration::from_millis(45) {
                    last_fade_step = now;
                    let cur = hw_brightness.or(expected_brightness).unwrap_or(target);
                    if cur == target {
                        fade_target = None;
                        expected_brightness = Some(target);
                        need_tip = true;
                    } else {
                        let next = if target > cur {
                            (cur + 2).min(target)
                        } else {
                            cur.saturating_sub(2).max(target)
                        };
                        if ddc::set_brightness(next) {
                            fade_fail_count = 0;
                            hw_brightness = Some(next);
                            expected_brightness = Some(next);
                            if next == target {
                                fade_target = None;
                                post_fade_verify_until = Some(now + Duration::from_secs(3));
                                need_tip = true;
                            }
                        } else {
                            fade_fail_count += 1;
                            if fade_fail_count >= 3 {
                                log("DDC/CI write failed 3 times, aborting current fade");
                                fade_target = None;
                                fade_fail_count = 0;
                            } else {
                                last_fade_step = now + Duration::from_millis(160);
                            }
                        }
                    }
                }
            }

            if sync_shared_cfg {
                *ctrl_shared_cfg.lock().unwrap() = cfg.clone();
            }

            // 8. Push tray snapshot if changed
            if need_tip {
                {
                    let mut s = ctrl_snap.lock().unwrap();
                    s.ha_connected = ha_connected;
                    s.lux = current_lux;
                    s.ceiling_on = ceiling_on;
                    s.ceiling_pct = ceiling_pct;
                    s.occupancy = occupancy;
                    s.screen_brightness = hw_brightness;
                    s.target_brightness = fade_target;
                    s.enabled = cfg.enabled;
                    s.learning_enabled = cfg.learning_enabled;
                    s.bidirectional_enabled = cfg.bidirectional_enabled;
                    s.away_dim_enabled = cfg.away_dim_enabled;
                    s.is_away_dimmed = is_away_dimmed;
                    s.paused_by_manual = paused_by_manual;
                    s.learned_count = learned_count;
                }
                notify_tooltip_refresh();
            }

            let sleep_ms = if fade_target.is_some() { 25 } else { 150 };
            thread::sleep(Duration::from_millis(sleep_ms));
        }

        log("AutoBrightness exited cleanly");
    });

    run_tray_loop(snapshot, action_tx);
    stop.store(true, Ordering::Relaxed);
}
