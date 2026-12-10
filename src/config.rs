use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurvePoint {
    pub lux: f64,
    pub brightness: f64,
    #[serde(default = "default_weight")]
    pub weight: f64,
}

fn default_weight() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_bidir_threshold() -> u32 {
    15
}

fn default_bidir_cooldown() -> u64 {
    12
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub ha_url: String,
    pub ha_token: String,
    pub lux_entity: String,
    pub light_entity: String,
    pub occupancy_entity: String,

    pub enabled: bool,
    pub learning_enabled: bool,
    pub away_dim_enabled: bool,
    #[serde(default = "default_true")]
    pub bidirectional_enabled: bool,
    #[serde(default)]
    pub bidirectional_allow_turn_on: bool,
    /// Manual screen delta <= threshold updates the curve (learning);
    /// delta > threshold triggers bidirectional room light sync.
    #[serde(default = "default_bidir_threshold")]
    pub bidirectional_threshold: u32,
    /// Anti-oscillation cooldown (seconds) after adjusting room light.
    #[serde(default = "default_bidir_cooldown")]
    pub bidirectional_cooldown_secs: u64,

    pub away_delay_secs: u64,
    pub away_brightness: u32,
    pub min_brightness: u32,
    pub max_brightness: u32,

    /// Seconds to pause auto-adjust after manual adjustment when learning is off.
    pub manual_pause_secs: u64,
    /// Minimum lux/brightness change needed to trigger adjustment (hysteresis).
    pub min_delta_brightness: u32,
    /// Seconds user manual brightness must stay stable before learning into curve.
    pub learn_settle_secs: u64,

    pub curve: Vec<CurvePoint>,
}

impl Config {
    pub fn default_curve() -> Vec<CurvePoint> {
        vec![
            CurvePoint { lux: 0.0, brightness: 20.0, weight: 1.0 },
            CurvePoint { lux: 15.0, brightness: 35.0, weight: 1.0 },
            CurvePoint { lux: 60.0, brightness: 52.0, weight: 1.0 },
            CurvePoint { lux: 200.0, brightness: 70.0, weight: 1.0 },
            CurvePoint { lux: 500.0, brightness: 88.0, weight: 1.0 },
            CurvePoint { lux: 1000.0, brightness: 100.0, weight: 1.0 },
        ]
    }

    pub fn default_with_token(token: String) -> Self {
        Self {
            ha_url: "ws://homeassistant.local:8123/api/websocket".to_string(),
            ha_token: token,
            lux_entity: "sensor.your_illuminance_sensor".to_string(),
            light_entity: "light.your_ceiling_light".to_string(),
            occupancy_entity: "binary_sensor.your_occupancy_sensor".to_string(),
            enabled: true,
            learning_enabled: true,
            away_dim_enabled: true,
            bidirectional_enabled: true,
            bidirectional_allow_turn_on: false,
            bidirectional_threshold: 15,
            bidirectional_cooldown_secs: 12,
            away_delay_secs: 120,
            away_brightness: 10,
            min_brightness: 15,
            max_brightness: 100,
            manual_pause_secs: 900,
            min_delta_brightness: 3,
            learn_settle_secs: 3,
            curve: Self::default_curve(),
        }
    }

    pub fn config_dir() -> PathBuf {
        #[cfg(windows)]
        {
            let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(base).join("AutoBrightness")
        }
        #[cfg(not(windows))]
        {
            if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
                if !xdg.trim().is_empty() {
                    return PathBuf::from(xdg).join("auto-brightness");
                }
            }
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".config").join("auto-brightness")
        }
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.json")
    }

    pub fn log_path() -> PathBuf {
        Self::config_dir().join("app.log")
    }

    pub fn load_or_create() -> Self {
        let dir = Self::config_dir();
        let _ = fs::create_dir_all(&dir);
        let path = Self::config_path();

        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<Config>(&text) {
                if cfg.curve.is_empty() {
                    cfg.curve = Self::default_curve();
                }
                return cfg;
            }
        }

        // Fallback: migrate token from .ha_token if present
        let token_file = dir.join(".ha_token");
        let token = fs::read_to_string(&token_file)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let cfg = Self::default_with_token(token);
        let _ = cfg.save();
        if token_file.exists() {
            let _ = fs::remove_file(&token_file);
        }
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = Self::config_dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = Self::config_path().with_extension("json.tmp");
        fs::write(&tmp, text).map_err(|e| e.to_string())?;
        fs::rename(&tmp, Self::config_path()).map_err(|e| e.to_string())?;
        Ok(())
    }
}
