use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

/// Raw click event emitted by the global low-level mouse hook.
/// Coordinates are always physical screen pixels (Per-Monitor V2 DPI aware).
#[derive(Debug, Clone, Copy)]
pub struct ClickTriggerEvent {
    pub screen_x: i32,
    pub screen_y: i32,
    /// Top-level `HWND` (stored as `isize` for `Send` safety across threads).
    pub target_hwnd: isize,
    pub timestamp_ms: u64,
}

/// Controls which windows `Alt + Left Click` intercepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowFilterMode {
    /// Intercept on any window except WeRead AI Companion itself and the Windows taskbar.
    AllWindows,
    /// Intercept only when the target process or title matches known reading apps / keywords.
    ReaderWhitelist,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookFilterConfig {
    pub mode: WindowFilterMode,
    pub keywords: Vec<String>,
}

impl Default for HookFilterConfig {
    fn default() -> Self {
        Self {
            mode: WindowFilterMode::AllWindows,
            keywords: vec![
                "weread".into(),
                "微信读书".into(),
                "yingyongbao".into(),
                "应用宝".into(),
                "androidemulator".into(),
                "tencent".into(),
                "sumatrapdf".into(),
                "acrobat".into(),
                "kindle".into(),
                "calibre".into(),
                "edge".into(),
                "chrome".into(),
            ],
        }
    }
}

/// Thread-safe runtime controls shared between Tauri commands/tray and the native hook callback.
pub struct HookSharedState {
    enabled: AtomicBool,
    filter: RwLock<HookFilterConfig>,
}

impl HookSharedState {
    pub fn new(enabled: bool, filter: HookFilterConfig) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            filter: RwLock::new(filter),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn filter_config(&self) -> HookFilterConfig {
        self.filter
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_filter_mode(&self, mode: WindowFilterMode) {
        if let Ok(mut g) = self.filter.write() {
            g.mode = mode;
        }
    }

    pub fn set_filter_config(&self, config: HookFilterConfig) {
        if let Ok(mut g) = self.filter.write() {
            *g = config;
        }
    }
}

/// Handle owning the background `WH_MOUSE_LL` OS thread. Dropping stops the hook cleanly.
pub struct MouseHookHandle {
    thread_id: Arc<AtomicU32>,
    join_handle: Option<JoinHandle<()>>,
}

impl Drop for MouseHookHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            let tid = self.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        windows::Win32::UI::WindowsAndMessaging::WM_QUIT,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Check whether a process/title pair satisfies the configured window filter.
pub fn matches_window_filter(
    config: &HookFilterConfig,
    process_name: &str,
    window_title: &str,
) -> bool {
    match config.mode {
        WindowFilterMode::AllWindows => true,
        WindowFilterMode::ReaderWhitelist => {
            let proc_lower = process_name.to_ascii_lowercase();
            let title_lower = window_title.to_lowercase();
            config.keywords.iter().any(|kw| {
                let k = kw.trim().to_lowercase();
                !k.is_empty() && (proc_lower.contains(&k) || title_lower.contains(&k))
            })
        }
    }
}

#[cfg(windows)]
struct GlobalHookContext {
    tx: mpsc::UnboundedSender<ClickTriggerEvent>,
    shared: Arc<HookSharedState>,
    own_pid: u32,
    suppress_next_lbuttonup: AtomicBool,
    suppress_timestamp_ms: AtomicU64,
}

#[cfg(windows)]
static HOOK_CTX: OnceLock<RwLock<Option<Arc<GlobalHookContext>>>> = OnceLock::new();

#[cfg(windows)]
fn hook_ctx_slot() -> &'static RwLock<Option<Arc<GlobalHookContext>>> {
    HOOK_CTX.get_or_init(|| RwLock::new(None))
}

/// Start the global Windows low-level mouse hook (`WH_MOUSE_LL`) on a dedicated OS thread.
///
/// The hook callback performs zero blocking work: when `Alt + Left Click` hits a qualifying
/// window, it suppresses both `WM_LBUTTONDOWN` and the matching `WM_LBUTTONUP` (preventing
/// page turns or native menus in WeRead) and immediately pushes coordinates over `tx`.
pub fn start_mouse_hook(
    shared: Arc<HookSharedState>,
    tx: mpsc::UnboundedSender<ClickTriggerEvent>,
) -> Result<MouseHookHandle> {
    #[cfg(not(windows))]
    {
        let _ = (shared, tx);
        return Ok(MouseHookHandle {
            thread_id: Arc::new(AtomicU32::new(0)),
            join_handle: None,
        });
    }

    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
            UnhookWindowsHookEx, MSG, WH_MOUSE_LL,
        };

        let ctx = Arc::new(GlobalHookContext {
            tx,
            shared,
            own_pid: unsafe { GetCurrentProcessId() },
            suppress_next_lbuttonup: AtomicBool::new(false),
            suppress_timestamp_ms: AtomicU64::new(0),
        });
        if let Ok(mut guard) = hook_ctx_slot().write() {
            *guard = Some(ctx);
        }

        let thread_id = Arc::new(AtomicU32::new(0));
        let thread_id_clone = Arc::clone(&thread_id);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

        let join_handle = thread::Builder::new()
            .name("weread-mouse-hook".into())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                thread_id_clone.store(tid, Ordering::SeqCst);

                let hmodule = GetModuleHandleW(None).unwrap_or_default();
                let hook_res = SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(low_level_mouse_proc),
                    HINSTANCE(hmodule.0),
                    0,
                );

                let hook = match hook_res {
                    Ok(h) => {
                        let _ = ready_tx.send(Ok(()));
                        h
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {err}")));
                        return;
                    }
                };

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = UnhookWindowsHookEx(hook);
                if let Ok(mut guard) = hook_ctx_slot().write() {
                    *guard = None;
                }
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(MouseHookHandle {
                thread_id,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => Err(anyhow::anyhow!(err)),
            Err(err) => Err(anyhow::anyhow!("mouse hook thread terminated early: {err}")),
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{HWND, LRESULT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetAncestor, GetClassNameW, GetWindowThreadProcessId, WindowFromPoint,
        GA_ROOT, MSLLHOOKSTRUCT, WM_LBUTTONDOWN, WM_LBUTTONUP,
    };

    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    if msg != WM_LBUTTONDOWN && msg != WM_LBUTTONUP {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let ctx = {
        let Ok(guard) = hook_ctx_slot().try_read() else {
            return CallNextHookEx(None, code, wparam, lparam);
        };
        guard.clone()
    };
    let Some(ctx) = ctx else {
        return CallNextHookEx(None, code, wparam, lparam);
    };

    if msg == WM_LBUTTONUP {
        if ctx.suppress_next_lbuttonup.swap(false, Ordering::SeqCst) {
            let down_ts = ctx.suppress_timestamp_ms.load(Ordering::Relaxed);
            if now_ms().saturating_sub(down_ts) <= 2500 {
                return LRESULT(1);
            }
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // WM_LBUTTONDOWN fast path
    if !ctx.shared.is_enabled() {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // Require Alt (left or right) to be held down.
    if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) == 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
    // Ignore software-injected mouse events (`LLMHF_INJECTED = 0x1`).
    if (info.flags & 0x01) != 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let pt = info.pt;
    let raw_hwnd = WindowFromPoint(pt);
    if raw_hwnd.0.is_null() {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let root_hwnd: HWND = {
        let ancestor = GetAncestor(raw_hwnd, GA_ROOT);
        if ancestor.0.is_null() {
            raw_hwnd
        } else {
            ancestor
        }
    };

    // Never intercept clicks inside our own Popover/Overlay windows.
    let mut target_pid = 0u32;
    GetWindowThreadProcessId(root_hwnd, Some(&mut target_pid));
    if target_pid == 0 || target_pid == ctx.own_pid {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // Never intercept clicks on the Windows taskbar.
    let mut class_buf = [0u16; 64];
    let class_len = GetClassNameW(root_hwnd, &mut class_buf);
    if class_len > 0 {
        let cls = String::from_utf16_lossy(&class_buf[..class_len as usize]);
        if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
            return CallNextHookEx(None, code, wparam, lparam);
        }
    }

    // Optional whitelist check (non-blocking local kernel/user32 reads only).
    if let Ok(filter_guard) = ctx.shared.filter.try_read() {
        if filter_guard.mode == WindowFilterMode::ReaderWhitelist {
            let title = crate::capture::read_window_title(root_hwnd);
            let proc_name = crate::capture::read_process_name_by_pid(target_pid);
            if !matches_window_filter(&filter_guard, &proc_name, &title) {
                return CallNextHookEx(None, code, wparam, lparam);
            }
        }
    }

    let ts = now_ms();
    ctx.suppress_timestamp_ms.store(ts, Ordering::Relaxed);
    ctx.suppress_next_lbuttonup.store(true, Ordering::SeqCst);

    let _ = ctx.tx.send(ClickTriggerEvent {
        screen_x: pt.x,
        screen_y: pt.y,
        target_hwnd: root_hwnd.0 as isize,
        timestamp_ms: ts,
    });

    // Swallow WM_LBUTTONDOWN so the underlying reading app does not turn pages or pop menus.
    LRESULT(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_modes_behave_as_expected() {
        let all = HookFilterConfig::default();
        assert!(matches_window_filter(&all, "notepad.exe", "Untitled"));

        let whitelist = HookFilterConfig {
            mode: WindowFilterMode::ReaderWhitelist,
            ..Default::default()
        };
        assert!(matches_window_filter(
            &whitelist,
            "AndroidEmulatorEx.exe",
            "微信读书 - 腾讯应用宝"
        ));
        assert!(matches_window_filter(
            &whitelist,
            "SumatraPDF.exe",
            "Designing Data-Intensive Applications.pdf"
        ));
        assert!(!matches_window_filter(
            &whitelist,
            "Code.exe",
            "main.rs - Visual Studio Code"
        ));
    }
}
