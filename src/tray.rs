use crate::config::Config;

#[derive(Debug, Clone)]
pub enum TrayAction {
    OpenSettings,
    ToggleEnabled,
    ToggleLearning,
    ToggleBidirectional,
    ToggleAwayDim,
    LearnNow,
    ResetCurve,
    ApplyConfig(Box<Config>),
    SetManualBrightness(u32),
    Exit,
}

#[derive(Debug, Clone)]
pub struct TraySnapshot {
    pub ha_connected: bool,
    pub lux: Option<f64>,
    pub ceiling_on: Option<bool>,
    pub ceiling_pct: u32,
    pub occupancy: Option<bool>,
    pub screen_brightness: Option<u32>,
    pub target_brightness: Option<u32>,
    pub enabled: bool,
    pub learning_enabled: bool,
    pub bidirectional_enabled: bool,
    pub away_dim_enabled: bool,
    pub is_away_dimmed: bool,
    pub paused_by_manual: bool,
    pub learned_count: usize,
}

impl Default for TraySnapshot {
    fn default() -> Self {
        Self {
            ha_connected: false,
            lux: None,
            ceiling_on: None,
            ceiling_pct: 0,
            occupancy: None,
            screen_brightness: None,
            target_brightness: None,
            enabled: true,
            learning_enabled: true,
            bidirectional_enabled: true,
            away_dim_enabled: true,
            is_away_dimmed: false,
            paused_by_manual: false,
            learned_count: 0,
        }
    }
}

impl TraySnapshot {
    pub fn tooltip(&self) -> String {
        let status = if !self.enabled {
            "已暂停"
        } else if !self.ha_connected {
            "连接HA中"
        } else if self.is_away_dimmed {
            "离座省电"
        } else if self.paused_by_manual {
            "手动优先"
        } else {
            "自动中"
        };
        let lux_s = self
            .lux
            .map(|v| format!("{:.0}lx", v))
            .unwrap_or_else(|| "--".to_string());
        let scr_s = self
            .screen_brightness
            .map(|v| format!("{}%", v))
            .unwrap_or_else(|| "--".to_string());
        let light_s = match self.ceiling_on {
            Some(true) => format!("灯{}%", self.ceiling_pct),
            Some(false) => "灯关".to_string(),
            None => "灯--".to_string(),
        };
        format!("自动亮度[{}] {} | {} | 屏{}", status, lux_s, light_s, scr_s)
    }

    pub fn menu_header(&self) -> String {
        let lux_s = self
            .lux
            .map(|v| format!("{:.0} lx", v))
            .unwrap_or_else(|| "--".to_string());
        let light_s = match self.ceiling_on {
            Some(true) => format!("开 {}%", self.ceiling_pct),
            Some(false) => "关".to_string(),
            None => "未知".to_string(),
        };
        let scr_s = self
            .screen_brightness
            .map(|v| format!("{}%", v))
            .unwrap_or_else(|| "--".to_string());
        let occ_s = match self.occupancy {
            Some(true) => "有人",
            Some(false) => "无人",
            None => "--",
        };
        format!("环境 {} | 吸顶灯 {} | {} | 屏幕 {}", lux_s, light_s, occ_s, scr_s)
    }
}

#[cfg(windows)]
mod imp {
    use super::{TrayAction, TraySnapshot};
    use crate::config::Config;
    use crate::log::log;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HBITMAP,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
    };
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW,
        PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
        TrackPopupMenu, TranslateMessage, HICON, ICONINFO, IDI_APPLICATION, MF_CHECKED, MF_GRAYED,
        MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
        TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
        WNDCLASSW,
    };

    const WM_TRAY: u32 = WM_APP + 1;
    const WM_UPDATE_TIP: u32 = WM_APP + 2;

    const CMD_OPEN_UI: usize = 1000;
    const CMD_TOGGLE_ENABLED: usize = 1001;
    const CMD_TOGGLE_LEARNING: usize = 1002;
    const CMD_TOGGLE_AWAY: usize = 1003;
    const CMD_LEARN_NOW: usize = 1004;
    const CMD_OPEN_CONFIG: usize = 1005;
    const CMD_RESET_CURVE: usize = 1006;
    const CMD_TOGGLE_AUTOSTART: usize = 1007;
    const CMD_EXIT: usize = 1008;
    const CMD_TOGGLE_BIDIR: usize = 1009;

    struct TrayContext {
        snapshot: Arc<Mutex<TraySnapshot>>,
        action_tx: std::sync::mpsc::Sender<TrayAction>,
        hicon: usize,
    }

    static TRAY_CTX: Mutex<Option<TrayContext>> = Mutex::new(None);
    static TRAY_HWND: Mutex<usize> = Mutex::new(0);
    static WM_TASKBAR_CREATED: std::sync::atomic::AtomicU32 =
        std::sync::atomic::AtomicU32::new(0);

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn fill_tip(buf: &mut [u16; 128], s: &str) {
        buf.fill(0);
        let w = to_wide(s);
        let n = w.len().min(127);
        buf[..n].copy_from_slice(&w[..n]);
        buf[127] = 0;
    }

    /// Create a crisp 32x32 Teal-accented sun icon via CreateDIBSection (high-DPI Win11 friendly).
    fn create_sun_icon() -> HICON {
        let w = 32i32;
        let h = 32i32;

        unsafe {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;

            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let color_bmp: HBITMAP = CreateDIBSection(
                std::ptr::null_mut(),
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if color_bmp.is_null() || bits.is_null() {
                return LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            }

            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            let cx = 15.5f32;
            let cy = 15.5f32;
            for y in 0..h {
                for x in 0..w {
                    let dx = x as f32 - cx;
                    let dy = y as f32 - cy;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let is_core = dist <= 7.8;
                    let is_ray = (dist >= 10.2 && dist <= 14.8)
                        && (dx.abs() <= 1.5
                            || dy.abs() <= 1.5
                            || (dx.abs() - dy.abs()).abs() <= 1.6);
                    pixels[(y * w + x) as usize] = if is_core {
                        0xFF2DD4BF // Fluent Teal 400 core
                    } else if is_ray {
                        0xFF0D9488 // Fluent Teal 600 rays
                    } else {
                        0x00000000
                    };
                }
            }

            let mask_bytes = vec![0u8; (h * 4) as usize];
            let mask_bmp: HBITMAP = CreateBitmap(w, h, 1, 1, mask_bytes.as_ptr() as *const _);
            let ii = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask_bmp,
                hbmColor: color_bmp,
            };
            let icon = CreateIconIndirect(&ii);
            DeleteObject(color_bmp);
            DeleteObject(mask_bmp);
            if icon.is_null() {
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
            } else {
                icon
            }
        }
    }

    fn is_autostart_enabled() -> bool {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = to_wide("AutoBrightness");
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return false;
            }
            let mut dtype: u32 = 0;
            let mut size: u32 = 0;
            let ok = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null_mut(),
                &mut dtype,
                std::ptr::null_mut(),
                &mut size,
            ) == 0;
            RegCloseKey(hkey);
            ok
        }
    }

    fn toggle_autostart() {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = to_wide("AutoBrightness");
        let enabled = is_autostart_enabled();
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
                return;
            }
            if enabled {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            } else if let Ok(exe) = std::env::current_exe() {
                let val = format!("\"{}\"", exe.display());
                let wval = to_wide(&val);
                let bytes = (wval.len() * 2) as u32;
                let _ = RegSetValueExW(
                    hkey,
                    val_name.as_ptr(),
                    0,
                    REG_SZ,
                    wval.as_ptr() as *const u8,
                    bytes,
                );
            }
            RegCloseKey(hkey);
        }
    }

    fn show_context_menu(hwnd: HWND) {
        let snap = {
            let guard = TRAY_CTX.lock().unwrap();
            guard
                .as_ref()
                .map(|c| c.snapshot.lock().unwrap().clone())
                .unwrap_or_default()
        };

        unsafe {
            let hmenu = CreatePopupMenu();
            if hmenu.is_null() {
                return;
            }

            let header = to_wide(&snap.menu_header());
            AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, header.as_ptr());

            let ha_line = to_wide(if snap.ha_connected {
                "Home Assistant: 已连接"
            } else {
                "Home Assistant: 重连中..."
            });
            AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, ha_line.as_ptr());
            AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());

            AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_OPEN_UI,
                to_wide("打开设置与曲线面板...").as_ptr(),
            );
            AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());

            let f_en = if snap.enabled { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(
                hmenu,
                MF_STRING | f_en,
                CMD_TOGGLE_ENABLED,
                to_wide("启用自动亮度调节").as_ptr(),
            );

            let f_lr = if snap.learning_enabled {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            AppendMenuW(
                hmenu,
                MF_STRING | f_lr,
                CMD_TOGGLE_LEARNING,
                to_wide("人在回路学习 (记住手动调光)").as_ptr(),
            );

            let f_bd = if snap.bidirectional_enabled {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            AppendMenuW(
                hmenu,
                MF_STRING | f_bd,
                CMD_TOGGLE_BIDIR,
                to_wide("双向联动 (调屏同步调吸顶灯)").as_ptr(),
            );

            let f_aw = if snap.away_dim_enabled {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            AppendMenuW(
                hmenu,
                MF_STRING | f_aw,
                CMD_TOGGLE_AWAY,
                to_wide("离座自动降亮度").as_ptr(),
            );

            AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_LEARN_NOW,
                to_wide("立即记住当前亮度").as_ptr(),
            );
            AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_OPEN_CONFIG,
                to_wide("打开配置与日志目录").as_ptr(),
            );
            AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_RESET_CURVE,
                to_wide("重置默认亮度曲线").as_ptr(),
            );

            let f_as = if is_autostart_enabled() {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            AppendMenuW(
                hmenu,
                MF_STRING | f_as,
                CMD_TOGGLE_AUTOSTART,
                to_wide("开机自启动").as_ptr(),
            );

            AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(hmenu, MF_STRING, CMD_EXIT, to_wide("退出").as_ptr());

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(hmenu);
        }
    }

    fn update_tray_tooltip(hwnd: HWND) {
        let (tip, hicon) = {
            let guard = TRAY_CTX.lock().unwrap();
            match guard.as_ref() {
                Some(c) => (c.snapshot.lock().unwrap().tooltip(), c.hicon),
                None => return,
            }
        };

        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_TIP | NIF_ICON;
            nid.hIcon = hicon as HICON;
            fill_tip(&mut nid.szTip, &tip);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn register_tray_icon(hwnd: HWND, hicon: HICON, tip: &str) -> bool {
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY;
            nid.hIcon = hicon;
            fill_tip(&mut nid.szTip, tip);
            Shell_NotifyIconW(NIM_ADD, &nid) != 0
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let tb_msg = WM_TASKBAR_CREATED.load(std::sync::atomic::Ordering::Relaxed);
        if tb_msg != 0 && msg == tb_msg {
            if let Ok(guard) = TRAY_CTX.lock() {
                if let Some(ctx) = guard.as_ref() {
                    let tip = ctx.snapshot.lock().unwrap().tooltip();
                    let ok = register_tray_icon(hwnd, ctx.hicon as HICON, &tip);
                    log(&format!("TaskbarCreated: re-registered tray icon ok={}", ok));
                }
            }
            return 0;
        }

        match msg {
            WM_TRAY => {
                let ev = (lparam & 0xFFFF) as u32;
                if ev == WM_LBUTTONUP {
                    if let Ok(guard) = TRAY_CTX.lock() {
                        if let Some(ctx) = guard.as_ref() {
                            let _ = ctx.action_tx.send(TrayAction::OpenSettings);
                        }
                    }
                } else if ev == WM_RBUTTONUP {
                    show_context_menu(hwnd);
                }
                0
            }
            WM_UPDATE_TIP => {
                update_tray_tooltip(hwnd);
                0
            }
            WM_COMMAND => {
                let id = wparam & 0xFFFF;
                match id {
                    CMD_OPEN_CONFIG => {
                        let dir = Config::config_dir();
                        let _ = Command::new("explorer.exe").arg(dir).spawn();
                    }
                    CMD_TOGGLE_AUTOSTART => {
                        toggle_autostart();
                    }
                    _ => {
                        let action = match id {
                            CMD_OPEN_UI => Some(TrayAction::OpenSettings),
                            CMD_TOGGLE_ENABLED => Some(TrayAction::ToggleEnabled),
                            CMD_TOGGLE_LEARNING => Some(TrayAction::ToggleLearning),
                            CMD_TOGGLE_BIDIR => Some(TrayAction::ToggleBidirectional),
                            CMD_TOGGLE_AWAY => Some(TrayAction::ToggleAwayDim),
                            CMD_LEARN_NOW => Some(TrayAction::LearnNow),
                            CMD_RESET_CURVE => Some(TrayAction::ResetCurve),
                            CMD_EXIT => Some(TrayAction::Exit),
                            _ => None,
                        };
                        if let Some(act) = action {
                            let is_exit = matches!(act, TrayAction::Exit);
                            if let Ok(guard) = TRAY_CTX.lock() {
                                if let Some(ctx) = guard.as_ref() {
                                    let _ = ctx.action_tx.send(act);
                                }
                            }
                            if is_exit {
                                PostQuitMessage(0);
                            }
                        }
                    }
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn notify_tooltip_refresh() {
        let hwnd = *TRAY_HWND.lock().unwrap();
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_UPDATE_TIP, 0, 0);
            }
        }
    }

    pub fn run_tray_loop(
        snapshot: Arc<Mutex<TraySnapshot>>,
        action_tx: std::sync::mpsc::Sender<TrayAction>,
    ) {
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let class_name = to_wide("AutoBrightnessTrayClass");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                to_wide("AutoBrightness").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                return;
            }
            *TRAY_HWND.lock().unwrap() = hwnd as usize;

            let hicon = create_sun_icon();
            {
                let mut guard = TRAY_CTX.lock().unwrap();
                *guard = Some(TrayContext {
                    snapshot: snapshot.clone(),
                    action_tx,
                    hicon: hicon as usize,
                });
            }

            let tb = RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr());
            WM_TASKBAR_CREATED.store(tb, std::sync::atomic::Ordering::Relaxed);

            let tip = snapshot.lock().unwrap().tooltip();
            let mut added = false;
            for attempt in 0..10 {
                if register_tray_icon(hwnd, hicon, &tip) {
                    added = true;
                    break;
                }
                if attempt < 9 {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
            log(&format!(
                "Tray icon registered: ok={} hicon_null={}",
                added,
                hicon.is_null()
            ));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            DestroyIcon(hicon);
            *TRAY_HWND.lock().unwrap() = 0;
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{TrayAction, TraySnapshot};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    pub fn notify_tooltip_refresh() {}

    pub fn run_tray_loop(
        _snapshot: Arc<Mutex<TraySnapshot>>,
        _action_tx: std::sync::mpsc::Sender<TrayAction>,
    ) {
        // Linux daemon mode: stay alive serving local Fluent UI and HA WebSocket
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    }
}

pub use imp::{notify_tooltip_refresh, run_tray_loop};
