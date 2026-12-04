use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

/// Minimum physical pixel pointer movement from `WM_LBUTTONDOWN` to enter drag-selection mode.
pub const DRAG_THRESHOLD_PX: i32 = 8;
/// Minimum interval (ms) between throttled `DragPreview` updates sent to the Overlay.
pub const DRAG_PREVIEW_THROTTLE_MS: u64 = 30;
/// Maximum press-to-release duration (ms) for which a paired `WM_LBUTTONUP` stays suppressed.
pub const MAX_PRESS_DURATION_MS: u64 = 15_000;

/// Gesture event emitted by the global low-level mouse hook (`WH_MOUSE_LL`).
/// Coordinates are always physical screen pixels (Per-Monitor V2 DPI aware).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookGestureEvent {
    Click {
        screen_x: i32,
        screen_y: i32,
        /// Top-level `HWND` (stored as `isize` for `Send` safety across threads).
        target_hwnd: isize,
        shift_held: bool,
        timestamp_ms: u64,
    },
    DragPreview {
        start_x: i32,
        start_y: i32,
        current_x: i32,
        current_y: i32,
        target_hwnd: isize,
        timestamp_ms: u64,
    },
    DragSelect {
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
        target_hwnd: isize,
        shift_held: bool,
        timestamp_ms: u64,
    },
}

impl HookGestureEvent {
    pub fn timestamp_ms(&self) -> u64 {
        match *self {
            HookGestureEvent::Click { timestamp_ms, .. }
            | HookGestureEvent::DragPreview { timestamp_ms, .. }
            | HookGestureEvent::DragSelect { timestamp_ms, .. } => timestamp_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActivePress {
    start_x: i32,
    start_y: i32,
    target_hwnd: isize,
    shift_held: bool,
    down_ts: u64,
    is_dragging: bool,
    last_preview_ts: u64,
}

/// Pure, non-blocking state machine tracking `Alt + Left Button` clicks and drags.
#[derive(Debug, Default)]
pub(crate) struct GestureTracker {
    active: Option<ActivePress>,
}

impl GestureTracker {
    fn exceeds_drag_threshold(start_x: i32, start_y: i32, x: i32, y: i32) -> bool {
        let dx = (x - start_x) as i64;
        let dy = (y - start_y) as i64;
        let thresh = DRAG_THRESHOLD_PX as i64;
        dx * dx + dy * dy >= thresh * thresh
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn on_down(
        &mut self,
        x: i32,
        y: i32,
        target_hwnd: isize,
        shift_held: bool,
        ts: u64,
    ) {
        self.active = Some(ActivePress {
            start_x: x,
            start_y: y,
            target_hwnd,
            shift_held,
            down_ts: ts,
            is_dragging: false,
            last_preview_ts: 0,
        });
    }

    pub(crate) fn on_move(&mut self, x: i32, y: i32, ts: u64) -> Option<HookGestureEvent> {
        let press = self.active.as_mut()?;
        if ts.saturating_sub(press.down_ts) > MAX_PRESS_DURATION_MS {
            self.active = None;
            return None;
        }

        if !press.is_dragging {
            if Self::exceeds_drag_threshold(press.start_x, press.start_y, x, y) {
                press.is_dragging = true;
                press.last_preview_ts = ts;
                return Some(HookGestureEvent::DragPreview {
                    start_x: press.start_x,
                    start_y: press.start_y,
                    current_x: x,
                    current_y: y,
                    target_hwnd: press.target_hwnd,
                    timestamp_ms: ts,
                });
            }
            return None;
        }

        if ts.saturating_sub(press.last_preview_ts) >= DRAG_PREVIEW_THROTTLE_MS {
            press.last_preview_ts = ts;
            return Some(HookGestureEvent::DragPreview {
                start_x: press.start_x,
                start_y: press.start_y,
                current_x: x,
                current_y: y,
                target_hwnd: press.target_hwnd,
                timestamp_ms: ts,
            });
        }

        None
    }

    /// Complete an active gesture on `WM_LBUTTONUP`.
    /// Returns `(should_swallow_up, optional_event)`.
    pub(crate) fn on_up(&mut self, x: i32, y: i32, ts: u64) -> (bool, Option<HookGestureEvent>) {
        let Some(press) = self.active.take() else {
            return (false, None);
        };
        if ts.saturating_sub(press.down_ts) > MAX_PRESS_DURATION_MS {
            return (false, None);
        }

        let dragged =
            press.is_dragging || Self::exceeds_drag_threshold(press.start_x, press.start_y, x, y);
        let event = if dragged {
            HookGestureEvent::DragSelect {
                start_x: press.start_x,
                start_y: press.start_y,
                end_x: x,
                end_y: y,
                target_hwnd: press.target_hwnd,
                shift_held: press.shift_held,
                timestamp_ms: ts,
            }
        } else {
            HookGestureEvent::Click {
                screen_x: press.start_x,
                screen_y: press.start_y,
                target_hwnd: press.target_hwnd,
                shift_held: press.shift_held,
                timestamp_ms: ts,
            }
        };

        (true, Some(event))
    }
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
    tx: mpsc::UnboundedSender<HookGestureEvent>,
    shared: Arc<HookSharedState>,
    own_pid: u32,
    /// Lock-free fast-path flag so ordinary `WM_MOUSEMOVE` skips lock acquisition completely.
    active_press: AtomicBool,
    tracker: Mutex<GestureTracker>,
}

#[cfg(windows)]
static HOOK_CTX: OnceLock<RwLock<Option<Arc<GlobalHookContext>>>> = OnceLock::new();

#[cfg(windows)]
fn hook_ctx_slot() -> &'static RwLock<Option<Arc<GlobalHookContext>>> {
    HOOK_CTX.get_or_init(|| RwLock::new(None))
}

/// Start the global Windows low-level mouse hook (`WH_MOUSE_LL`) on a dedicated OS thread.
///
/// The hook callback performs zero blocking work: when `Alt + Left Button` hits a qualifying
/// window, it suppresses `WM_LBUTTONDOWN` and the paired `WM_LBUTTONUP` (preventing page turns
/// or native menus in WeRead), never swallows `WM_MOUSEMOVE` (keeping cursor movement smooth),
/// and pushes `Click`, throttled `DragPreview`, or `DragSelect` events over `tx`.
pub fn start_mouse_hook(
    shared: Arc<HookSharedState>,
    tx: mpsc::UnboundedSender<HookGestureEvent>,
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
            active_press: AtomicBool::new(false),
            tracker: Mutex::new(GestureTracker::default()),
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
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetAncestor, GetClassNameW, GetWindowThreadProcessId, WindowFromPoint,
        GA_ROOT, MSLLHOOKSTRUCT, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    if msg != WM_LBUTTONDOWN && msg != WM_LBUTTONUP && msg != WM_MOUSEMOVE {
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

    // Fast path for WM_MOUSEMOVE: zero locking when no intercepted Alt+Left press is active.
    if msg == WM_MOUSEMOVE {
        if !ctx.active_press.load(Ordering::Relaxed) {
            return CallNextHookEx(None, code, wparam, lparam);
        }
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if (info.flags & 0x01) == 0 {
            if let Ok(mut tracker) = ctx.tracker.try_lock() {
                let ev = tracker.on_move(info.pt.x, info.pt.y, now_ms());
                if !tracker.is_active() {
                    ctx.active_press.store(false, Ordering::Release);
                }
                if let Some(event) = ev {
                    let _ = ctx.tx.send(event);
                }
            }
        }
        // Never swallow WM_MOUSEMOVE so cursor tracking stays completely smooth.
        return CallNextHookEx(None, code, wparam, lparam);
    }

    // WM_LBUTTONUP: always swallow paired release even if Alt was released mid-drag.
    if msg == WM_LBUTTONUP {
        if !ctx.active_press.load(Ordering::Acquire) {
            return CallNextHookEx(None, code, wparam, lparam);
        }
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let (swallow, event) = if let Ok(mut tracker) = ctx.tracker.try_lock() {
            let res = tracker.on_up(info.pt.x, info.pt.y, now_ms());
            ctx.active_press.store(tracker.is_active(), Ordering::Release);
            res
        } else {
            ctx.active_press.store(false, Ordering::Release);
            (false, None)
        };
        if let Some(ev) = event {
            let _ = ctx.tx.send(ev);
        }
        if swallow {
            return LRESULT(1);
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

    let shift_held = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
    let ts = now_ms();
    if let Ok(mut tracker) = ctx.tracker.try_lock() {
        tracker.on_down(pt.x, pt.y, root_hwnd.0 as isize, shift_held, ts);
        ctx.active_press.store(true, Ordering::Release);
    }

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

    #[test]
    fn gesture_tracker_distinguishes_click_and_throttled_drag() {
        let mut tracker = GestureTracker::default();

        // Short movement below 8px threshold -> Click with shift state preserved.
        tracker.on_down(100, 200, 42, true, 1_000);
        assert!(tracker.on_move(103, 204, 1_010).is_none());
        let (swallow, ev) = tracker.on_up(104, 204, 1_050);
        assert!(swallow);
        assert_eq!(
            ev,
            Some(HookGestureEvent::Click {
                screen_x: 100,
                screen_y: 200,
                target_hwnd: 42,
                shift_held: true,
                timestamp_ms: 1_050,
            })
        );
        assert!(!tracker.is_active());

        // Longer movement >= 8px -> throttled DragPreview + DragSelect even after several seconds.
        tracker.on_down(200, 300, 99, false, 2_000);
        let p1 = tracker.on_move(212, 302, 2_010);
        assert!(matches!(p1, Some(HookGestureEvent::DragPreview { current_x: 212, .. })));
        // Throttled within 30ms
        assert!(tracker.on_move(240, 305, 2_025).is_none());
        // Emits after >= 30ms
        let p2 = tracker.on_move(280, 310, 2_045);
        assert!(matches!(p2, Some(HookGestureEvent::DragPreview { current_x: 280, .. })));

        // Releasing 8s later (within 15s timeout) still swallows up and completes DragSelect.
        let (swallow2, ev2) = tracker.on_up(360, 340, 10_000);
        assert!(swallow2);
        assert_eq!(
            ev2,
            Some(HookGestureEvent::DragSelect {
                start_x: 200,
                start_y: 300,
                end_x: 360,
                end_y: 340,
                target_hwnd: 99,
                shift_held: false,
                timestamp_ms: 10_000,
            })
        );
    }

    #[test]
    fn gesture_tracker_expires_after_timeout_without_swallowing() {
        let mut tracker = GestureTracker::default();
        tracker.on_down(100, 100, 10, false, 1_000);
        let (swallow, ev) = tracker.on_up(150, 100, 1_000 + MAX_PRESS_DURATION_MS + 1);
        assert!(!swallow);
        assert!(ev.is_none());
    }
}
