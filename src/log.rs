use crate::config::Config;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

static LOG_LOCK: Mutex<()> = Mutex::new(());
static RECENT_LOGS: Mutex<Option<VecDeque<String>>> = Mutex::new(None);

fn current_timestamp() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("t+{}", secs)
    }
}

pub fn log(msg: &str) {
    let _g = LOG_LOCK.lock();
    let line = format!("[{}] {}", current_timestamp(), msg);

    if let Ok(mut guard) = RECENT_LOGS.lock() {
        let q = guard.get_or_insert_with(|| VecDeque::with_capacity(64));
        if q.len() >= 50 {
            q.pop_front();
        }
        q.push_back(line.clone());
    }

    let path = Config::log_path();
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 512 * 1024 {
            let _ = fs::rename(&path, path.with_extension("log.old"));
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{}", line);
    }
}

pub fn recent_logs() -> Vec<String> {
    if let Ok(guard) = RECENT_LOGS.lock() {
        if let Some(q) = guard.as_ref() {
            return q.iter().cloned().collect();
        }
    }
    Vec::new()
}
