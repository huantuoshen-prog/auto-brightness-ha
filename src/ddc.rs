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

/// Read current brightness (0..=100) from the first DDC/CI capable monitor.
pub fn get_brightness() -> Option<u32> {
    for hmon in list_hmonitors() {
        let mut count: u32 = 0;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) } == 0 || count == 0 {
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
                    GetMonitorBrightness(pm.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b)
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

/// Set brightness (0..=100) on all DDC/CI capable monitors.
pub fn set_brightness(target_pct: u32) -> bool {
    let target_pct = target_pct.min(100);
    let mut any_ok = false;
    for hmon in list_hmonitors() {
        let mut count: u32 = 0;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) } == 0 || count == 0 {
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
