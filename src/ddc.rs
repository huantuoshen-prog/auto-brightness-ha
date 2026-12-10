#[derive(Debug, Clone, serde::Serialize)]
pub struct DisplayInfo {
    pub backend: String,
    pub name: String,
    pub supported: bool,
    pub current: Option<u32>,
}

#[cfg(windows)]
mod imp {
    use super::DisplayInfo;
    use std::mem::zeroed;
    use std::thread;
    use std::time::Duration;
    use windows_sys::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
    };
    use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

    struct EnumCtx {
        monitors: Vec<HMONITOR>,
    }

    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let ctx = &mut *(lparam as *mut EnumCtx);
        ctx.monitors.push(hmon);
        1
    }

    fn list_hmonitors() -> Vec<HMONITOR> {
        let mut ctx = EnumCtx {
            monitors: Vec::new(),
        };
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(enum_proc),
                &mut ctx as *mut EnumCtx as LPARAM,
            );
        }
        ctx.monitors
    }

    fn desc_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).trim().to_string()
    }

    pub fn probe_display_info() -> DisplayInfo {
        for hmon in list_hmonitors() {
            let mut count: u32 = 0;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) } == 0
                || count == 0
            {
                continue;
            }
            let mut arr: Vec<PHYSICAL_MONITOR> = vec![unsafe { zeroed() }; count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, count, arr.as_mut_ptr()) } == 0 {
                continue;
            }
            let mut info = None;
            for pm in &arr {
                let desc = pm.szPhysicalMonitorDescription;
                let name = desc_to_string(&desc);
                let mut min_b: u32 = 0;
                let mut cur_b: u32 = 0;
                let mut max_b: u32 = 0;
                let ok = unsafe {
                    GetMonitorBrightness(pm.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b)
                } != 0;
                let cur = if ok {
                    if max_b > min_b {
                        Some((((cur_b.saturating_sub(min_b)) * 100) / (max_b - min_b)).min(100))
                    } else {
                        Some(cur_b.min(100))
                    }
                } else {
                    None
                };
                info = Some(DisplayInfo {
                    backend: "Win32 DDC/CI (Dxva2)".to_string(),
                    name: if name.is_empty() {
                        "External Monitor".to_string()
                    } else {
                        name
                    },
                    supported: ok,
                    current: cur,
                });
                if ok {
                    break;
                }
            }
            unsafe { DestroyPhysicalMonitors(count, arr.as_ptr()) };
            if let Some(d) = info {
                return d;
            }
        }
        DisplayInfo {
            backend: "Win32 DDC/CI (Dxva2)".to_string(),
            name: "No DDC/CI Display Detected".to_string(),
            supported: false,
            current: None,
        }
    }

    pub fn get_brightness() -> Option<u32> {
        for hmon in list_hmonitors() {
            let mut count: u32 = 0;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) } == 0
                || count == 0
            {
                continue;
            }
            let mut arr: Vec<PHYSICAL_MONITOR> = vec![unsafe { zeroed() }; count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, count, arr.as_mut_ptr()) } == 0 {
                continue;
            }
            let mut result = None;
            for pm in &arr {
                let mut min_b: u32 = 0;
                let mut cur_b: u32 = 0;
                let mut max_b: u32 = 0;
                for attempt in 0..2 {
                    if unsafe {
                        GetMonitorBrightness(
                            pm.hPhysicalMonitor,
                            &mut min_b,
                            &mut cur_b,
                            &mut max_b,
                        )
                    } != 0
                    {
                        if max_b > min_b {
                            let pct = ((cur_b.saturating_sub(min_b)) * 100) / (max_b - min_b);
                            result = Some(pct.min(100));
                        } else {
                            result = Some(cur_b.min(100));
                        }
                        break;
                    }
                    if attempt == 0 {
                        thread::sleep(Duration::from_millis(40));
                    }
                }
                if result.is_some() {
                    break;
                }
            }
            unsafe { DestroyPhysicalMonitors(count, arr.as_ptr()) };
            if result.is_some() {
                return result;
            }
        }
        None
    }

    pub fn set_brightness(target_pct: u32) -> bool {
        let target_pct = target_pct.min(100);
        let mut any_ok = false;
        for hmon in list_hmonitors() {
            let mut count: u32 = 0;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) } == 0
                || count == 0
            {
                continue;
            }
            let mut arr: Vec<PHYSICAL_MONITOR> = vec![unsafe { zeroed() }; count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, count, arr.as_mut_ptr()) } == 0 {
                continue;
            }
            for pm in &arr {
                let mut min_b: u32 = 0;
                let mut cur_b: u32 = 0;
                let mut max_b: u32 = 100;
                let val = if unsafe {
                    GetMonitorBrightness(pm.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b)
                } != 0
                    && max_b > min_b
                {
                    min_b + (target_pct * (max_b - min_b) + 50) / 100
                } else {
                    target_pct
                };
                for attempt in 0..2 {
                    if unsafe { SetMonitorBrightness(pm.hPhysicalMonitor, val) } != 0 {
                        any_ok = true;
                        break;
                    }
                    if attempt == 0 {
                        thread::sleep(Duration::from_millis(40));
                    }
                }
            }
            unsafe { DestroyPhysicalMonitors(count, arr.as_ptr()) };
        }
        any_ok
    }
}

#[cfg(not(windows))]
mod imp {
    use super::DisplayInfo;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn sysfs_backlight_dir() -> Option<PathBuf> {
        let entries = fs::read_dir("/sys/class/backlight").ok()?;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.join("brightness").exists() && p.join("max_brightness").exists() {
                return Some(p);
            }
        }
        None
    }

    fn get_sysfs_brightness() -> Option<u32> {
        let dir = sysfs_backlight_dir()?;
        let cur: u64 = fs::read_to_string(dir.join("brightness"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let max: u64 = fs::read_to_string(dir.join("max_brightness"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        if max == 0 {
            return None;
        }
        Some(((cur * 100) / max).min(100) as u32)
    }

    fn set_sysfs_brightness(target_pct: u32) -> bool {
        let Some(dir) = sysfs_backlight_dir() else {
            return false;
        };
        let Ok(max_s) = fs::read_to_string(dir.join("max_brightness")) else {
            return false;
        };
        let Ok(max) = max_s.trim().parse::<u64>() else {
            return false;
        };
        let val = ((target_pct.min(100) as u64) * max + 50) / 100;
        fs::write(dir.join("brightness"), val.to_string()).is_ok()
    }

    fn get_ddcutil_brightness() -> Option<u32> {
        let out = Command::new("ddcutil")
            .args(["getvcp", "10", "--brief"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        // Format: "VCP 10 C 70 100"
        let s = String::from_utf8_lossy(&out.stdout);
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() >= 5 {
            let cur: u32 = parts[3].parse().ok()?;
            let max: u32 = parts[4].parse().ok()?;
            if max > 0 {
                return Some(((cur * 100) / max).min(100));
            }
        }
        None
    }

    fn set_ddcutil_brightness(target_pct: u32) -> bool {
        Command::new("ddcutil")
            .args([
                "setvcp",
                "10",
                &target_pct.min(100).to_string(),
                "--noverify",
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    pub fn probe_display_info() -> DisplayInfo {
        if let Some(cur) = get_ddcutil_brightness() {
            return DisplayInfo {
                backend: "Linux DDC/CI (ddcutil)".to_string(),
                name: "External Monitor".to_string(),
                supported: true,
                current: Some(cur),
            };
        }
        if let Some(dir) = sysfs_backlight_dir() {
            let name = dir
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Backlight".to_string());
            let cur = get_sysfs_brightness();
            return DisplayInfo {
                backend: "Linux sysfs backlight".to_string(),
                name,
                supported: cur.is_some(),
                current: cur,
            };
        }
        DisplayInfo {
            backend: "Linux (ddcutil / sysfs)".to_string(),
            name: "No Display Backend Available".to_string(),
            supported: false,
            current: None,
        }
    }

    pub fn get_brightness() -> Option<u32> {
        get_ddcutil_brightness().or_else(get_sysfs_brightness)
    }

    pub fn set_brightness(target_pct: u32) -> bool {
        if set_ddcutil_brightness(target_pct) {
            return true;
        }
        set_sysfs_brightness(target_pct)
    }
}

pub use imp::{get_brightness, probe_display_info, set_brightness};
