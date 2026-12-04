pub mod capture;
pub mod context_store;
pub mod input_hook;
pub mod ocr;
pub mod paragraph_cluster;
pub mod window_manager;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tokio::sync::mpsc;

use crate::capture::{CaptureMethod, FrameFingerprint, TargetWindowInfo};
use crate::context_store::{
    CachedPage, ContextStore, OverlayPayload, SelectionPayload, SelectionStatus,
};
use crate::input_hook::{
    ClickTriggerEvent, HookFilterConfig, HookSharedState, MouseHookHandle, WindowFilterMode,
};
use crate::ocr::{OcrEngine, OcrLine, Rect};
use crate::paragraph_cluster::{ColumnSide, PageIndex};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const TRAY_ID_STATUS: &str = "status";
const TRAY_ID_TOGGLE: &str = "toggle_hook";
const TRAY_ID_FILTER: &str = "toggle_filter";
const TRAY_ID_DEMO: &str = "demo_selection";
const TRAY_ID_HIDE: &str = "hide_windows";
const TRAY_ID_QUIT: &str = "quit";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompanionStatus {
    pub app_version: String,
    pub hook_enabled: bool,
    pub filter_mode: WindowFilterMode,
    pub ocr_engine: String,
    pub recent_pages_count: usize,
    pub pinned: bool,
}

pub struct AppState {
    pub store: Mutex<ContextStore>,
    pub hook_shared: Arc<HookSharedState>,
    pub ocr_engine_name: String,
    /// Guard timestamp (ms) to ignore transient blur events right after programmatically showing Popover.
    pub last_shown_ms: AtomicU64,
    /// Holds the native mouse hook handle alive for the app lifetime.
    pub _hook_handle: Mutex<Option<MouseHookHandle>>,
    /// Tray menu handles so we can refresh labels dynamically.
    pub tray_toggle_item: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub tray_filter_item: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub tray_status_item: Mutex<Option<MenuItem<tauri::Wry>>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

fn refresh_tray_labels(state: &AppState) {
    let enabled = state.hook_shared.is_enabled();
    let filter_mode = state.hook_shared.filter_config().mode;

    if let Ok(guard) = state.tray_status_item.lock() {
        if let Some(item) = guard.as_ref() {
            let label = if enabled {
                format!("WeRead 陪读助手 v{APP_VERSION} · 监听中 (Alt + 左键)")
            } else {
                format!("WeRead 陪读助手 v{APP_VERSION} · 已暂停")
            };
            let _ = item.set_text(label);
        }
    }
    if let Ok(guard) = state.tray_toggle_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_text(if enabled {
                "暂停 Alt+左键取段"
            } else {
                "启用 Alt+左键取段"
            });
        }
    }
    if let Ok(guard) = state.tray_filter_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_text(match filter_mode {
                WindowFilterMode::AllWindows => "拦截范围：全部桌面窗口（点击切换白名单）",
                WindowFilterMode::ReaderWhitelist => "拦截范围：仅阅读器白名单（点击切换全部）",
            });
        }
    }
}

#[tauri::command]
fn get_latest_selection(state: State<'_, Arc<AppState>>) -> Option<SelectionPayload> {
    state.store.lock().ok()?.latest_selection()
}

#[tauri::command]
fn get_latest_overlay(state: State<'_, Arc<AppState>>) -> Option<OverlayPayload> {
    state.store.lock().ok()?.latest_overlay()
}

#[tauri::command]
fn get_companion_status(state: State<'_, Arc<AppState>>) -> CompanionStatus {
    let (recent_pages_count, pinned) = state
        .store
        .lock()
        .map(|s| (s.recent_pages_count(), s.is_pinned()))
        .unwrap_or((0, false));
    CompanionStatus {
        app_version: APP_VERSION.to_string(),
        hook_enabled: state.hook_shared.is_enabled(),
        filter_mode: state.hook_shared.filter_config().mode,
        ocr_engine: state.ocr_engine_name.clone(),
        recent_pages_count,
        pinned,
    }
}

#[tauri::command]
fn set_popover_pinned(
    pinned: bool,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let updated = {
        let mut store = state.store.lock().ok()?;
        store.set_pinned(pinned);
        store.latest_selection()
    };
    if let Some(ref payload) = updated {
        if let Some(popover) = app.get_webview_window("popover") {
            let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, payload);
        }
    }
    updated
}

#[tauri::command]
fn hide_companion_windows(state: State<'_, Arc<AppState>>, app: AppHandle) {
    if let Ok(mut store) = state.store.lock() {
        store.set_latest_overlay(None);
    }
    window_manager::hide_all_windows(&app);
}

#[tauri::command]
fn toggle_hook_enabled(enabled: bool, state: State<'_, Arc<AppState>>) -> bool {
    state.hook_shared.set_enabled(enabled);
    refresh_tray_labels(&state);
    enabled
}

#[tauri::command]
fn set_window_filter_mode(mode: WindowFilterMode, state: State<'_, Arc<AppState>>) -> WindowFilterMode {
    state.hook_shared.set_filter_mode(mode.clone());
    refresh_tray_labels(&state);
    mode
}

#[tauri::command]
fn adjust_paragraph_lines(
    delta_top: i32,
    delta_bottom: i32,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let (updated_hit, window_info, payload) = {
        let mut store = state.store.lock().ok()?;
        let (hit, win) = store.adjust_active_range(delta_top, delta_bottom)?;
        let mut sel = store.latest_selection()?;
        sel.id = store.next_seq();
        sel.paragraph_text = hit.paragraph_text.clone();
        sel.line_range = hit.line_range;
        sel.column_line_count = hit.column_line_count;
        store.set_latest_selection(sel.clone());
        (hit, win, sel)
    };

    state.last_shown_ms.store(now_ms(), Ordering::SeqCst);
    if let Ok(overlay_payload) = window_manager::show_overlay_for_hit(&app, &window_info, &updated_hit)
    {
        if let Ok(mut store) = state.store.lock() {
            store.set_latest_overlay(Some(overlay_payload));
        }
    }

    if let Some(popover) = app.get_webview_window("popover") {
        let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, &payload);
    }

    Some(payload)
}

#[tauri::command]
fn trigger_demo_selection(state: State<'_, Arc<AppState>>, app: AppHandle) {
    show_demo_selection(&app, &state);
}

/// Populate a realistic dual-column Chinese reading page demo so users can immediately verify
/// Overlay highlighting, Popover layout, and `↑/↓` line-range adjustment from the system tray.
fn show_demo_selection(app: &AppHandle, state: &Arc<AppState>) {
    let demo_lines = vec![
        OcrLine {
            text: "第二章 深度阅读与主动提问".into(),
            bbox: Rect::new(80.0, 60.0, 420.0, 96.0),
            score: 0.99,
        },
        OcrLine {
            text: "真正的阅读从来不是单向的信息灌输，而是一场".into(),
            bbox: Rect::new(124.0, 122.0, 520.0, 146.0),
            score: 0.98,
        },
        OcrLine {
            text: "跨越时空的对话。当读者在某一段落停顿、追问并".into(),
            bbox: Rect::new(80.0, 156.0, 520.0, 180.0),
            score: 0.98,
        },
        OcrLine {
            text: "把新概念与既有经验建立连接时，知识才真正内化。".into(),
            bbox: Rect::new(80.0, 190.0, 512.0, 214.0),
            score: 0.98,
        },
        OcrLine {
            text: "在双栏电子书排版中，段落往往紧密排布并夹杂".into(),
            bbox: Rect::new(124.0, 226.0, 520.0, 250.0),
            score: 0.97,
        },
        OcrLine {
            text: "其他读者的热门划线。借助本地 OCR 与双栏聚类，".into(),
            bbox: Rect::new(80.0, 260.0, 520.0, 284.0),
            score: 0.97,
        },
        OcrLine {
            text: "按住 Alt 左键点一下即可完整提取当前自然段。".into(),
            bbox: Rect::new(80.0, 294.0, 460.0, 318.0),
            score: 0.97,
        },
        // Right column
        OcrLine {
            text: "右栏延续前文讨论：为什么上下文对陪读至关重要？".into(),
            bbox: Rect::new(664.0, 122.0, 1080.0, 146.0),
            score: 0.98,
        },
        OcrLine {
            text: "因为书中随处可见“这种现象”“前者”等指代词，只".into(),
            bbox: Rect::new(620.0, 156.0, 1080.0, 180.0),
            score: 0.98,
        },
        OcrLine {
            text: "有同时携带整页与近页记忆，AI 才能给出精准解答。".into(),
            bbox: Rect::new(620.0, 190.0, 1060.0, 214.0),
            score: 0.98,
        },
    ];

    let work_area = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let pos = m.position();
            let sz = m.size();
            let scale = m.scale_factor();
            (
                Rect::new(
                    pos.x as f64,
                    pos.y as f64,
                    (pos.x + sz.width as i32) as f64,
                    (pos.y + sz.height as i32) as f64 - 48.0 * scale,
                ),
                scale,
            )
        })
        .unwrap_or((Rect::new(0.0, 0.0, 1920.0, 1032.0), 1.0));

    let win_w = 1160.0;
    let win_h = 640.0;
    let origin_x = (work_area.0.center_x() - win_w * 0.5).max(work_area.0.x1 + 24.0);
    let origin_y = (work_area.0.center_y() - win_h * 0.5).max(work_area.0.y1 + 24.0);
    let window_rect = Rect::from_xywh(origin_x, origin_y, win_w, win_h);

    let win_info = TargetWindowInfo {
        hwnd: -1,
        pid: 0,
        title: "演示模式 · 微信读书双栏样页".into(),
        process_name: "demo".into(),
        window_rect,
        raw_window_rect: window_rect,
        monitor_work_area: work_area.0,
        scale_factor: work_area.1,
        possibly_elevated: false,
    };

    let (hit, payload, pinned) = {
        let Ok(mut store) = state.store.lock() else {
            return;
        };
        let page_index = PageIndex::build(&demo_lines, 1160, 640, &store.cluster_config);
        store.set_current_page(CachedPage {
            hwnd: -1,
            fingerprint: FrameFingerprint { grid: vec![0; 64 * 64] },
            window: win_info.clone(),
            page_index,
            ocr_engine: format!("{} (演示)", state.ocr_engine_name),
            capture_method: CaptureMethod::WindowsGraphicsCapture,
        });
        let Some(hit) = store.hit_current_page(260.0, 168.0) else {
            return;
        };
        let page_ctx = store
            .current_page()
            .map(|p| p.page_index.page_context.clone())
            .unwrap_or_default();
        let id = store.next_seq();
        let pinned = store.is_pinned();
        let payload = SelectionPayload {
            id,
            status: SelectionStatus::Matched,
            message: Some("演示段落已就绪 · 在任意窗口按住 Alt + 左键即可实时取段".into()),
            paragraph_text: hit.paragraph_text.clone(),
            page_context_preview: truncate_preview(&page_ctx, 180),
            page_context_chars: page_ctx.chars().count(),
            recent_pages_count: store.recent_pages_count(),
            column: hit.column,
            is_dual_column: true,
            line_range: hit.line_range,
            column_line_count: hit.column_line_count,
            window_title: win_info.title.clone(),
            process_name: win_info.process_name.clone(),
            ocr_engine: state.ocr_engine_name.clone(),
            capture_method: "Demo".into(),
            cache_hit: false,
            capture_ms: 0,
            ocr_ms: 0,
            pinned,
            possibly_elevated: false,
        };
        store.set_latest_selection(payload.clone());
        (hit, payload, pinned)
    };

    if let Ok(overlay_payload) = window_manager::show_overlay_for_hit(app, &win_info, &hit) {
        if let Ok(mut store) = state.store.lock() {
            store.set_latest_overlay(Some(overlay_payload));
        }
    }

    let para_screen = hit
        .paragraph_bbox
        .offset(win_info.window_rect.x1, win_info.window_rect.y1);
    let pop_sz = window_manager::current_popover_physical_size(app, win_info.scale_factor);
    let anchor = window_manager::compute_popover_anchor(
        para_screen,
        win_info.monitor_work_area,
        pop_sz,
        win_info.scale_factor,
        hit.column,
    );

    state.last_shown_ms.store(now_ms(), Ordering::SeqCst);
    window_manager::show_popover_with_payload(app, &payload, Some(anchor), pinned);
}

/// Core Phase 1 end-to-end pipeline executed off the UI thread upon each `Alt + Left Click`:
/// Window capture -> Frame fingerprint cache check -> Local OCR -> Dual-column clustering -> Overlay + Popover.
async fn process_click_trigger(
    event: ClickTriggerEvent,
    app: AppHandle,
    state: Arc<AppState>,
    ocr_engine: Arc<dyn OcrEngine>,
) {
    tracing::info!(
        screen_x = event.screen_x,
        screen_y = event.screen_y,
        hwnd = event.target_hwnd,
        "Alt + Left Click intercepted"
    );

    // Hide previous overlay so it does not appear inside the newly captured frame.
    window_manager::hide_overlay(&app);

    let capture_start = Instant::now();
    let capture_res = tokio::task::spawn_blocking(move || {
        capture::capture_target_window(event.target_hwnd, event.screen_x, event.screen_y)
    })
    .await;

    let capture_ms = capture_start.elapsed().as_millis() as u64;
    let captured = match capture_res {
        Ok(Ok(cap)) => cap,
        Ok(Err(err)) => {
            tracing::error!("Window capture failed: {err:#}");
            emit_error_card(
                &app,
                &state,
                format!("窗口截屏失败：{err}"),
                event.screen_x,
                event.screen_y,
            );
            return;
        }
        Err(join_err) => {
            tracing::error!("Capture worker panicked: {join_err}");
            return;
        }
    };

    let rx = event.screen_x as f64 - captured.window.window_rect.x1;
    let ry = event.screen_y as f64 - captured.window.window_rect.y1;

    // Fast path: check same-page frame fingerprint cache.
    let cache_hit = state
        .store
        .lock()
        .map(|s| s.is_same_cached_page(captured.window.hwnd, &captured.fingerprint))
        .unwrap_or(false);

    let mut ocr_ms = 0u64;
    if cache_hit {
        if let Ok(mut store) = state.store.lock() {
            store.update_cached_window_info(captured.window.clone());
        }
        tracing::info!(capture_ms, "Same-page fingerprint cache hit (OCR skipped)");
    } else {
        let ocr_start = Instant::now();
        let engine = Arc::clone(&ocr_engine);
        let img = captured.image.clone();
        let ocr_res = tokio::task::spawn_blocking(move || engine.recognize(&img)).await;
        ocr_ms = ocr_start.elapsed().as_millis() as u64;

        let raw_lines = match ocr_res {
            Ok(Ok(lines)) => lines,
            Ok(Err(err)) => {
                tracing::error!("OCR failed: {err:#}");
                emit_error_card(
                    &app,
                    &state,
                    format!("本地 OCR 识别失败：{err}"),
                    event.screen_x,
                    event.screen_y,
                );
                return;
            }
            Err(join_err) => {
                tracing::error!("OCR worker panicked: {join_err}");
                return;
            }
        };

        let cluster_cfg = state
            .store
            .lock()
            .map(|s| s.cluster_config.clone())
            .unwrap_or_default();
        let page_index = PageIndex::build(
            &raw_lines,
            captured.image.width,
            captured.image.height,
            &cluster_cfg,
        );

        tracing::info!(
            capture_ms,
            ocr_ms,
            raw_lines = raw_lines.len(),
            dual_column = page_index.is_dual_column,
            left_lines = page_index.left_lines.len(),
            right_lines = page_index.right_lines.len(),
            method = ?captured.method,
            "OCR & dual-column clustering completed"
        );

        if let Ok(mut store) = state.store.lock() {
            store.set_current_page(CachedPage {
                hwnd: captured.window.hwnd,
                fingerprint: captured.fingerprint,
                window: captured.window.clone(),
                page_index,
                ocr_engine: ocr_engine.name().to_string(),
                capture_method: captured.method,
            });
        }
    }

    let (hit_opt, payload, pinned) = {
        let Ok(mut store) = state.store.lock() else {
            return;
        };
        let hit = store.hit_current_page(rx, ry);
        let (is_dual_column, page_ctx) = store
            .current_page()
            .map(|p| (p.page_index.is_dual_column, p.page_index.page_context.clone()))
            .unwrap_or((false, String::new()));
        let id = store.next_seq();
        let pinned = store.is_pinned();

        let payload = match &hit {
            Some(h) => SelectionPayload {
                id,
                status: SelectionStatus::Matched,
                message: None,
                paragraph_text: h.paragraph_text.clone(),
                page_context_preview: truncate_preview(&page_ctx, 180),
                page_context_chars: page_ctx.chars().count(),
                recent_pages_count: store.recent_pages_count(),
                column: h.column,
                is_dual_column,
                line_range: h.line_range,
                column_line_count: h.column_line_count,
                window_title: captured.window.title.clone(),
                process_name: captured.window.process_name.clone(),
                ocr_engine: ocr_engine.name().to_string(),
                capture_method: captured.method.label().to_string(),
                cache_hit,
                capture_ms,
                ocr_ms,
                pinned,
                possibly_elevated: captured.window.possibly_elevated,
            },
            None => SelectionPayload {
                id,
                status: SelectionStatus::NoTextHit,
                message: Some(
                    "点击位置附近未命中正文段落，请尝试直接按住 Alt 点击文字行上。".into(),
                ),
                paragraph_text: String::new(),
                page_context_preview: truncate_preview(&page_ctx, 180),
                page_context_chars: page_ctx.chars().count(),
                recent_pages_count: store.recent_pages_count(),
                column: ColumnSide::Single,
                is_dual_column,
                line_range: (0, 0),
                column_line_count: 0,
                window_title: captured.window.title.clone(),
                process_name: captured.window.process_name.clone(),
                ocr_engine: ocr_engine.name().to_string(),
                capture_method: captured.method.label().to_string(),
                cache_hit,
                capture_ms,
                ocr_ms,
                pinned,
                possibly_elevated: captured.window.possibly_elevated,
            },
        };

        store.set_latest_selection(payload.clone());
        (hit, payload, pinned)
    };

    let pop_size = window_manager::current_popover_physical_size(&app, captured.window.scale_factor);
    let anchor = if let Some(ref hit) = hit_opt {
        if let Ok(overlay_payload) = window_manager::show_overlay_for_hit(&app, &captured.window, hit)
        {
            if let Ok(mut store) = state.store.lock() {
                store.set_latest_overlay(Some(overlay_payload));
            }
        }
        let para_screen = hit
            .paragraph_bbox
            .offset(captured.window.window_rect.x1, captured.window.window_rect.y1);
        window_manager::compute_popover_anchor(
            para_screen,
            captured.window.monitor_work_area,
            pop_size,
            captured.window.scale_factor,
            hit.column,
        )
    } else {
        window_manager::hide_overlay(&app);
        let click_box = Rect::from_xywh(event.screen_x as f64, event.screen_y as f64, 12.0, 24.0);
        window_manager::compute_popover_anchor(
            click_box,
            captured.window.monitor_work_area,
            pop_size,
            captured.window.scale_factor,
            ColumnSide::Single,
        )
    };

    state.last_shown_ms.store(now_ms(), Ordering::SeqCst);
    window_manager::show_popover_with_payload(&app, &payload, Some(anchor), pinned);
}

fn emit_error_card(
    app: &AppHandle,
    state: &Arc<AppState>,
    msg: String,
    click_x: i32,
    click_y: i32,
) {
    let (payload, pinned) = {
        let Ok(mut store) = state.store.lock() else {
            return;
        };
        let id = store.next_seq();
        let pinned = store.is_pinned();
        let payload = SelectionPayload {
            id,
            status: SelectionStatus::Error,
            message: Some(msg),
            paragraph_text: String::new(),
            page_context_preview: String::new(),
            page_context_chars: 0,
            recent_pages_count: store.recent_pages_count(),
            column: ColumnSide::Single,
            is_dual_column: false,
            line_range: (0, 0),
            column_line_count: 0,
            window_title: String::new(),
            process_name: String::new(),
            ocr_engine: state.ocr_engine_name.clone(),
            capture_method: "Error".into(),
            cache_hit: false,
            capture_ms: 0,
            ocr_ms: 0,
            pinned,
            possibly_elevated: false,
        };
        store.set_latest_selection(payload.clone());
        (payload, pinned)
    };

    window_manager::hide_overlay(app);
    let anchor = (click_x + 16, click_y + 16);
    state.last_shown_ms.store(now_ms(), Ordering::SeqCst);
    window_manager::show_popover_with_payload(app, &payload, Some(anchor), pinned);
}

fn setup_tray(app: &AppHandle, state: &Arc<AppState>) -> tauri::Result<()> {
    let status_item = MenuItem::with_id(
        app,
        TRAY_ID_STATUS,
        format!("WeRead 陪读助手 v{APP_VERSION} · 监听中 (Alt + 左键)"),
        false,
        None::<&str>,
    )?;
    let toggle_item = MenuItem::with_id(
        app,
        TRAY_ID_TOGGLE,
        "暂停 Alt+左键取段",
        true,
        None::<&str>,
    )?;
    let filter_item = MenuItem::with_id(
        app,
        TRAY_ID_FILTER,
        "拦截范围：全部桌面窗口（点击切换白名单）",
        true,
        None::<&str>,
    )?;
    let demo_item = MenuItem::with_id(
        app,
        TRAY_ID_DEMO,
        "打开演示段落卡片（测试浮窗）",
        true,
        None::<&str>,
    )?;
    let hide_item = MenuItem::with_id(
        app,
        TRAY_ID_HIDE,
        "隐藏浮窗与高亮",
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, TRAY_ID_QUIT, "退出 WeRead 陪读助手", true, None::<&str>)?;

    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;

    let menu = Menu::with_items(
        app,
        &[
            &status_item,
            &sep1,
            &toggle_item,
            &filter_item,
            &demo_item,
            &hide_item,
            &sep2,
            &quit_item,
        ],
    )?;

    if let Ok(mut g) = state.tray_status_item.lock() {
        *g = Some(status_item);
    }
    if let Ok(mut g) = state.tray_toggle_item.lock() {
        *g = Some(toggle_item);
    }
    if let Ok(mut g) = state.tray_filter_item.lock() {
        *g = Some(filter_item);
    }

    let state_menu = Arc::clone(state);
    let state_click = Arc::clone(state);

    let icon = tauri::include_image!("icons/32x32.png");

    TrayIconBuilder::new()
        .icon(icon)
        .tooltip(format!(
            "WeRead AI Companion v{APP_VERSION} · 按住 Alt + 左键点击段落"
        ))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            TRAY_ID_TOGGLE => {
                let next = !state_menu.hook_shared.is_enabled();
                state_menu.hook_shared.set_enabled(next);
                refresh_tray_labels(&state_menu);
            }
            TRAY_ID_FILTER => {
                let cur = state_menu.hook_shared.filter_config().mode;
                let next = match cur {
                    WindowFilterMode::AllWindows => WindowFilterMode::ReaderWhitelist,
                    WindowFilterMode::ReaderWhitelist => WindowFilterMode::AllWindows,
                };
                state_menu.hook_shared.set_filter_mode(next);
                refresh_tray_labels(&state_menu);
            }
            TRAY_ID_DEMO => {
                show_demo_selection(app, &state_menu);
            }
            TRAY_ID_HIDE => {
                if let Ok(mut store) = state_menu.store.lock() {
                    store.set_latest_overlay(None);
                }
                window_manager::hide_all_windows(app);
            }
            TRAY_ID_QUIT => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(popover) = app.get_webview_window("popover") {
                    if popover.is_visible().unwrap_or(false) {
                        window_manager::hide_all_windows(app);
                    } else {
                        let has_selection = state_click
                            .store
                            .lock()
                            .ok()
                            .and_then(|s| s.latest_selection())
                            .is_some();
                        if has_selection {
                            state_click.last_shown_ms.store(now_ms(), Ordering::SeqCst);
                            let _ = popover.show();
                            let _ = popover.set_focus();
                        } else {
                            show_demo_selection(app, &state_click);
                        }
                    }
                }
            }
        })
        .build(app)?;

    Ok(())
}

pub fn run() {
    capture::enable_per_monitor_v2_dpi();

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let ocr_engine: Arc<dyn OcrEngine> = match ocr::create_default_ocr_engine() {
        Ok(engine) => {
            tracing::info!(engine = engine.name(), "Initialized local OCR engine");
            Arc::from(engine)
        }
        Err(err) => {
            tracing::error!("Failed to initialize default OCR engine: {err:#}");
            Arc::new(ocr::rapid_ocr::RapidOcrEngine::new("models"))
        }
    };

    let hook_shared = Arc::new(HookSharedState::new(true, HookFilterConfig::default()));
    let (click_tx, mut click_rx) = mpsc::unbounded_channel::<ClickTriggerEvent>();

    let hook_handle = match input_hook::start_mouse_hook(Arc::clone(&hook_shared), click_tx) {
        Ok(handle) => {
            tracing::info!("Global WH_MOUSE_LL Alt+LeftClick hook installed");
            Some(handle)
        }
        Err(err) => {
            tracing::error!("Failed to start global mouse hook: {err:#}");
            None
        }
    };

    let app_state = Arc::new(AppState {
        store: Mutex::new(ContextStore::default()),
        hook_shared,
        ocr_engine_name: ocr_engine.name().to_string(),
        last_shown_ms: AtomicU64::new(0),
        _hook_handle: Mutex::new(hook_handle),
        tray_toggle_item: Mutex::new(None),
        tray_filter_item: Mutex::new(None),
        tray_status_item: Mutex::new(None),
    });

    let state_for_setup = Arc::clone(&app_state);
    let state_for_events = Arc::clone(&app_state);
    let ocr_for_worker = Arc::clone(&ocr_engine);

    tauri::Builder::default()
        .manage(app_state)
        .setup(move |app| {
            let handle = app.handle().clone();
            window_manager::configure_overlay_window(&handle);
            setup_tray(&handle, &state_for_setup)?;

            // Spawn background worker that consumes hook click events without blocking WH_MOUSE_LL.
            let worker_app = handle.clone();
            let worker_state = Arc::clone(&state_for_setup);
            let worker_ocr = Arc::clone(&ocr_for_worker);
            tauri::async_runtime::spawn(async move {
                let mut last_ts = 0u64;
                while let Some(mut ev) = click_rx.recv().await {
                    // Drain any queued bursts and keep the latest click.
                    while let Ok(newer) = click_rx.try_recv() {
                        ev = newer;
                    }
                    if ev.timestamp_ms.saturating_sub(last_ts) < 120 {
                        continue;
                    }
                    last_ts = ev.timestamp_ms;
                    process_click_trigger(
                        ev,
                        worker_app.clone(),
                        Arc::clone(&worker_state),
                        Arc::clone(&worker_ocr),
                    )
                    .await;
                }
            });

            Ok(())
        })
        .on_window_event(move |window, event| {
            if window.label() == "popover" {
                match event {
                    WindowEvent::Focused(false) => {
                        let elapsed =
                            now_ms().saturating_sub(state_for_events.last_shown_ms.load(Ordering::SeqCst));
                        let pinned = state_for_events
                            .store
                            .lock()
                            .map(|s| s.is_pinned())
                            .unwrap_or(false);
                        // Auto-hide unpinned Popover + Overlay when clicking outside,
                        // with a brief grace window right after showing.
                        if !pinned && elapsed > 250 {
                            window_manager::hide_all_windows(window.app_handle());
                        }
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        window_manager::hide_all_windows(window.app_handle());
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_latest_selection,
            get_latest_overlay,
            get_companion_status,
            set_popover_pinned,
            hide_companion_windows,
            toggle_hook_enabled,
            set_window_filter_mode,
            adjust_paragraph_lines,
            trigger_demo_selection,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WeRead AI Companion");
}
