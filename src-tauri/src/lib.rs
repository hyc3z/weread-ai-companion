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
    CachedPage, ContextStore, OverlayPayload, SelectionMode, SelectionPayload, SelectionStatus,
};
use crate::input_hook::{
    HookFilterConfig, HookGestureEvent, HookSharedState, MouseHookHandle, WindowFilterMode,
};
use crate::ocr::{OcrEngine, OcrLine, Rect};
use crate::paragraph_cluster::{ColumnSide, PageIndex};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const TRAY_ID_STATUS: &str = "status";
const TRAY_ID_TOGGLE: &str = "toggle_hook";
const TRAY_ID_FILTER: &str = "toggle_filter";
const TRAY_ID_APPEND: &str = "toggle_append_mode";
const TRAY_ID_STITCH: &str = "toggle_auto_stitch";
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
    pub append_mode: bool,
    pub auto_stitch_cross_column: bool,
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
    pub tray_append_item: Mutex<Option<MenuItem<tauri::Wry>>>,
    pub tray_stitch_item: Mutex<Option<MenuItem<tauri::Wry>>>,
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
    let (append_mode, auto_stitch) = state
        .store
        .lock()
        .map(|s| (s.is_append_mode(), s.is_auto_stitch()))
        .unwrap_or((false, true));

    if let Ok(guard) = state.tray_status_item.lock() {
        if let Some(item) = guard.as_ref() {
            let label = if enabled {
                format!("WeRead 陪读助手 v{APP_VERSION} · 监听中 (Alt+点 / Alt+拖 / Alt+Shift+点)")
            } else {
                format!("WeRead 陪读助手 v{APP_VERSION} · 已暂停")
            };
            let _ = item.set_text(label);
        }
    }
    if let Ok(guard) = state.tray_toggle_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_text(if enabled {
                "暂停 Alt 全局取段/划词"
            } else {
                "启用 Alt 全局取段/划词"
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
    if let Ok(guard) = state.tray_append_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_text(if append_mode {
                "叠加模式：已开启（Alt+左键自动叠加）"
            } else {
                "叠加模式：已关闭（点击开启单手叠加）"
            });
        }
    }
    if let Ok(guard) = state.tray_stitch_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_text(if auto_stitch {
                "跨栏断句续接：已开启（点击关闭）"
            } else {
                "跨栏断句续接：已关闭（点击开启）"
            });
        }
    }
}

fn sync_overlay_and_emit(app: &AppHandle, state: &Arc<AppState>) -> Option<SelectionPayload> {
    let (payload, win_opt, blocks, focus_rects, mode) = {
        let mut store = state.store.lock().ok()?;
        let payload = store.sync_latest_selection()?;
        let win_opt = store.current_page().map(|p| p.window.clone());
        let blocks = store.selected_blocks().to_vec();
        let focus_rects = store.focus_rects().to_vec();
        let mode = store.selection_mode();
        (payload, win_opt, blocks, focus_rects, mode)
    };

    state.last_shown_ms.store(now_ms(), Ordering::SeqCst);
    if let Some(win) = win_opt {
        if let Ok(overlay_opt) =
            window_manager::show_overlay_for_selection(app, &win, &blocks, &focus_rects, mode)
        {
            if let Ok(mut store) = state.store.lock() {
                store.set_latest_overlay(overlay_opt);
            }
        }
    } else {
        window_manager::hide_overlay(app);
        if let Ok(mut store) = state.store.lock() {
            store.set_latest_overlay(None);
        }
    }

    if let Some(popover) = app.get_webview_window("popover") {
        let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, &payload);
    }
    Some(payload)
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
    let (recent_pages_count, pinned, append_mode, auto_stitch_cross_column) = state
        .store
        .lock()
        .map(|s| {
            (
                s.recent_pages_count(),
                s.is_pinned(),
                s.is_append_mode(),
                s.is_auto_stitch(),
            )
        })
        .unwrap_or((0, false, false, true));
    CompanionStatus {
        app_version: APP_VERSION.to_string(),
        hook_enabled: state.hook_shared.is_enabled(),
        filter_mode: state.hook_shared.filter_config().mode,
        ocr_engine: state.ocr_engine_name.clone(),
        recent_pages_count,
        pinned,
        append_mode,
        auto_stitch_cross_column,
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
fn set_append_mode(
    enabled: bool,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let updated = {
        let mut store = state.store.lock().ok()?;
        store.set_append_mode(enabled);
        store.latest_selection()
    };
    refresh_tray_labels(&state);
    if let Some(ref payload) = updated {
        if let Some(popover) = app.get_webview_window("popover") {
            let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, payload);
        }
    }
    updated
}

#[tauri::command]
fn set_auto_stitch(
    enabled: bool,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let updated = {
        let mut store = state.store.lock().ok()?;
        store.set_auto_stitch(enabled);
        store.latest_selection()
    };
    refresh_tray_labels(&state);
    if let Some(ref payload) = updated {
        if let Some(popover) = app.get_webview_window("popover") {
            let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, payload);
        }
    }
    updated
}

#[tauri::command]
fn remove_selected_block(
    block_id: u64,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let removed = state
        .store
        .lock()
        .ok()?
        .remove_selected_block(block_id);
    if !removed {
        return state.store.lock().ok()?.latest_selection();
    }
    sync_overlay_and_emit(&app, &state)
}

#[tauri::command]
fn clear_stacked_blocks(
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let ok = state.store.lock().ok()?.clear_stacked_blocks();
    if !ok {
        return state.store.lock().ok()?.latest_selection();
    }
    sync_overlay_and_emit(&app, &state)
}

#[tauri::command]
fn set_focus_span(
    focus_text: Option<String>,
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Option<SelectionPayload> {
    let ok = state.store.lock().ok()?.set_focus_span(focus_text);
    if !ok {
        return state.store.lock().ok()?.latest_selection();
    }
    sync_overlay_and_emit(&app, &state)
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
    {
        let mut store = state.store.lock().ok()?;
        store.adjust_active_range(delta_top, delta_bottom)?;
    }
    sync_overlay_and_emit(&app, &state)
}

#[tauri::command]
fn trigger_demo_selection(state: State<'_, Arc<AppState>>, app: AppHandle) {
    show_demo_selection(&app, &state);
}

/// Populate a realistic dual-column Chinese reading page demo so users can immediately verify
/// Overlay highlighting, Popover layout, inline span focus, and `↑/↓` line-range adjustment.
fn show_demo_selection(app: &AppHandle, state: &Arc<AppState>) {
    let demo_lines = vec![
        OcrLine {
            text: "第二章 深度阅读与主动提问".into(),
            bbox: Rect::new(80.0, 60.0, 420.0, 96.0),
            score: 0.99,
            words: Vec::new(),
        },
        OcrLine {
            text: "真正的阅读从来不是单向的信息灌输，而是一场".into(),
            bbox: Rect::new(124.0, 122.0, 520.0, 146.0),
            score: 0.98,
            words: Vec::new(),
        },
        OcrLine {
            text: "跨越时空的对话。当读者在某一段落停顿、追问并".into(),
            bbox: Rect::new(80.0, 156.0, 520.0, 180.0),
            score: 0.98,
            words: Vec::new(),
        },
        OcrLine {
            text: "把新概念与既有经验建立连接时，知识才真正内化。".into(),
            bbox: Rect::new(80.0, 190.0, 512.0, 214.0),
            score: 0.98,
            words: Vec::new(),
        },
        OcrLine {
            text: "在双栏电子书排版中，段落往往紧密排布并夹杂".into(),
            bbox: Rect::new(124.0, 226.0, 520.0, 250.0),
            score: 0.97,
            words: Vec::new(),
        },
        OcrLine {
            text: "其他读者的热门划线。借助本地 OCR 与双栏聚类，".into(),
            bbox: Rect::new(80.0, 260.0, 520.0, 284.0),
            score: 0.97,
            words: Vec::new(),
        },
        OcrLine {
            text: "按住 Alt 左键点一下即可完整提取当前自然段，跨栏断".into(),
            bbox: Rect::new(80.0, 294.0, 520.0, 318.0),
            score: 0.97,
            words: Vec::new(),
        },
        // Right column (continues left column's final broken sentence seamlessly)
        OcrLine {
            text: "句也能自动无缝续接。此外按住 Alt 拖拽即可精准划词。".into(),
            bbox: Rect::new(620.0, 122.0, 1080.0, 146.0),
            score: 0.98,
            words: Vec::new(),
        },
        OcrLine {
            text: "因为书中随处可见“这种现象”“前者”等指代词，只".into(),
            bbox: Rect::new(664.0, 166.0, 1080.0, 190.0),
            score: 0.98,
            words: Vec::new(),
        },
        OcrLine {
            text: "有同时携带整页与近页记忆，AI 才能给出精准解答。".into(),
            bbox: Rect::new(620.0, 200.0, 1060.0, 224.0),
            score: 0.98,
            words: Vec::new(),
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

    let (blocks, active_bbox, active_col, payload, pinned) = {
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
        let Some(blocks) = store.select_at_point(260.0, 270.0, false) else {
            return;
        };
        let active = store
            .active_current_page_block()
            .cloned()
            .or_else(|| blocks.last().cloned())
            .unwrap();
        let page_ctx = store
            .current_page()
            .map(|p| p.page_index.page_context.clone())
            .unwrap_or_default();
        let block_context = store.composed_block_context();
        let id = store.next_seq();
        let pinned = store.is_pinned();
        let payload = SelectionPayload {
            id,
            status: SelectionStatus::Matched,
            message: Some(
                "演示段落已就绪（展示跨栏自动续接）· 可在下方原文直接划选词句体验聚焦".into(),
            ),
            selection_mode: store.selection_mode(),
            focus_text: None,
            block_context: block_context.clone(),
            paragraph_text: block_context,
            blocks: store.block_summaries(),
            page_context_preview: truncate_preview(&page_ctx, 180),
            page_context_chars: page_ctx.chars().count(),
            recent_pages_count: store.recent_pages_count(),
            column: active.column,
            is_dual_column: true,
            line_range: active.line_range,
            column_line_count: active.column_line_count,
            append_mode: store.is_append_mode(),
            auto_stitch_cross_column: store.is_auto_stitch(),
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
        (blocks, active.paragraph_bbox, active.column, payload, pinned)
    };

    if let Ok(overlay_opt) = window_manager::show_overlay_for_selection(
        app,
        &win_info,
        &blocks,
        &[],
        SelectionMode::Paragraph,
    ) {
        if let Ok(mut store) = state.store.lock() {
            store.set_latest_overlay(overlay_opt);
        }
    }

    let para_screen = active_bbox.offset(win_info.window_rect.x1, win_info.window_rect.y1);
    let pop_sz = window_manager::current_popover_physical_size(app, win_info.scale_factor);
    let anchor = window_manager::compute_popover_anchor(
        para_screen,
        win_info.monitor_work_area,
        pop_sz,
        win_info.scale_factor,
        active_col,
    );

    state.last_shown_ms.store(now_ms(), Ordering::SeqCst);
    window_manager::show_popover_with_payload(app, &payload, Some(anchor), pinned);
}

/// Core end-to-end pipeline executed off the UI thread upon each completed `Alt + Click`
/// (`Click`) or `Alt + Drag` (`DragSelect`) gesture.
async fn process_gesture_action(
    event: HookGestureEvent,
    app: AppHandle,
    state: Arc<AppState>,
    ocr_engine: Arc<dyn OcrEngine>,
) {
    let (target_hwnd, anchor_pt_x, anchor_pt_y) = match event {
        HookGestureEvent::Click {
            screen_x,
            screen_y,
            target_hwnd,
            shift_held,
            ..
        } => {
            tracing::info!(
                screen_x,
                screen_y,
                hwnd = target_hwnd,
                shift_held,
                "Alt + Left Click intercepted"
            );
            (target_hwnd, screen_x, screen_y)
        }
        HookGestureEvent::DragSelect {
            start_x,
            start_y,
            end_x,
            end_y,
            target_hwnd,
            ..
        } => {
            tracing::info!(
                start_x,
                start_y,
                end_x,
                end_y,
                hwnd = target_hwnd,
                "Alt + Left Drag selection intercepted"
            );
            (target_hwnd, end_x, end_y)
        }
        HookGestureEvent::DragPreview { .. } => return,
    };

    // Hide previous overlay / drag preview so it does not appear inside the captured frame.
    window_manager::hide_overlay(&app);

    let capture_start = Instant::now();
    let capture_res = tokio::task::spawn_blocking(move || {
        capture::capture_target_window(target_hwnd, anchor_pt_x, anchor_pt_y)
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
                anchor_pt_x,
                anchor_pt_y,
            );
            return;
        }
        Err(join_err) => {
            tracing::error!("Capture worker panicked: {join_err}");
            return;
        }
    };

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
                    anchor_pt_x,
                    anchor_pt_y,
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

    let (matched_anchor_opt, overlay_blocks, overlay_focus_rects, selection_mode, payload, pinned) = {
        let Ok(mut store) = state.store.lock() else {
            return;
        };

        let (is_dual_column, page_ctx) = store
            .current_page()
            .map(|p| (p.page_index.is_dual_column, p.page_index.page_context.clone()))
            .unwrap_or((false, String::new()));

        let (matched, no_hit_msg, anchor_box_col): (bool, &'static str, Option<(Rect, ColumnSide)>) =
            match event {
                HookGestureEvent::Click {
                    screen_x,
                    screen_y,
                    shift_held,
                    ..
                } => {
                    let rx = screen_x as f64 - captured.window.window_rect.x1;
                    let ry = screen_y as f64 - captured.window.window_rect.y1;
                    let append = shift_held || store.is_append_mode();
                    if store.select_at_point(rx, ry, append).is_some() {
                        let anchor = store
                            .active_current_page_block()
                            .map(|b| (b.paragraph_bbox, b.column));
                        (true, "", anchor)
                    } else {
                        (
                            false,
                            "点击位置附近未命中正文段落，请尝试直接按住 Alt 点击文字行上。",
                            None,
                        )
                    }
                }
                HookGestureEvent::DragSelect {
                    start_x,
                    start_y,
                    end_x,
                    end_y,
                    ..
                } => {
                    let sx = start_x as f64 - captured.window.window_rect.x1;
                    let sy = start_y as f64 - captured.window.window_rect.y1;
                    let ex = end_x as f64 - captured.window.window_rect.x1;
                    let ey = end_y as f64 - captured.window.window_rect.y1;
                    if let Some(span) = store.select_span(sx, sy, ex, ey) {
                        let col = store
                            .active_current_page_block()
                            .map(|b| b.column)
                            .unwrap_or(ColumnSide::Single);
                        (true, "", Some((span.focus_bbox, col)))
                    } else {
                        (
                            false,
                            "划选区域未命中正文文字，请按住 Alt 从正文词句起止位置拖动。",
                            None,
                        )
                    }
                }
                HookGestureEvent::DragPreview { .. } => return,
            };

        let id = store.next_seq();
        let pinned = store.is_pinned();
        let append_mode = store.is_append_mode();
        let auto_stitch = store.is_auto_stitch();
        let mode = store.selection_mode();

        let payload = if matched {
            let block_context = store.composed_block_context();
            let active = store
                .active_current_page_block()
                .or_else(|| store.selected_blocks().last());
            SelectionPayload {
                id,
                status: SelectionStatus::Matched,
                message: None,
                selection_mode: mode,
                focus_text: store.focus_text().map(str::to_string),
                block_context: block_context.clone(),
                paragraph_text: block_context,
                blocks: store.block_summaries(),
                page_context_preview: truncate_preview(&page_ctx, 180),
                page_context_chars: page_ctx.chars().count(),
                recent_pages_count: store.recent_pages_count(),
                column: active.map(|b| b.column).unwrap_or(ColumnSide::Single),
                is_dual_column,
                line_range: active.map(|b| b.line_range).unwrap_or((0, 0)),
                column_line_count: active.map(|b| b.column_line_count).unwrap_or(0),
                append_mode,
                auto_stitch_cross_column: auto_stitch,
                window_title: captured.window.title.clone(),
                process_name: captured.window.process_name.clone(),
                ocr_engine: ocr_engine.name().to_string(),
                capture_method: captured.method.label().to_string(),
                cache_hit,
                capture_ms,
                ocr_ms,
                pinned,
                possibly_elevated: captured.window.possibly_elevated,
            }
        } else {
            SelectionPayload {
                id,
                status: SelectionStatus::NoTextHit,
                message: Some(no_hit_msg.into()),
                selection_mode: SelectionMode::Paragraph,
                focus_text: None,
                block_context: String::new(),
                paragraph_text: String::new(),
                blocks: Vec::new(),
                page_context_preview: truncate_preview(&page_ctx, 180),
                page_context_chars: page_ctx.chars().count(),
                recent_pages_count: store.recent_pages_count(),
                column: ColumnSide::Single,
                is_dual_column,
                line_range: (0, 0),
                column_line_count: 0,
                append_mode,
                auto_stitch_cross_column: auto_stitch,
                window_title: captured.window.title.clone(),
                process_name: captured.window.process_name.clone(),
                ocr_engine: ocr_engine.name().to_string(),
                capture_method: captured.method.label().to_string(),
                cache_hit,
                capture_ms,
                ocr_ms,
                pinned,
                possibly_elevated: captured.window.possibly_elevated,
            }
        };

        let blocks = if matched {
            store.selected_blocks().to_vec()
        } else {
            Vec::new()
        };
        let focus_rects = if matched {
            store.focus_rects().to_vec()
        } else {
            Vec::new()
        };
        store.set_latest_selection(payload.clone());
        (anchor_box_col, blocks, focus_rects, mode, payload, pinned)
    };

    let pop_size = window_manager::current_popover_physical_size(&app, captured.window.scale_factor);
    let anchor = if let Some((anchor_img_bbox, col)) = matched_anchor_opt {
        if let Ok(overlay_opt) = window_manager::show_overlay_for_selection(
            &app,
            &captured.window,
            &overlay_blocks,
            &overlay_focus_rects,
            selection_mode,
        ) {
            if let Ok(mut store) = state.store.lock() {
                store.set_latest_overlay(overlay_opt);
            }
        }
        let target_screen =
            anchor_img_bbox.offset(captured.window.window_rect.x1, captured.window.window_rect.y1);
        window_manager::compute_popover_anchor(
            target_screen,
            captured.window.monitor_work_area,
            pop_size,
            captured.window.scale_factor,
            col,
        )
    } else {
        window_manager::hide_overlay(&app);
        if let Ok(mut store) = state.store.lock() {
            store.set_latest_overlay(None);
        }
        let click_box = Rect::from_xywh(anchor_pt_x as f64, anchor_pt_y as f64, 12.0, 24.0);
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
            selection_mode: SelectionMode::Paragraph,
            focus_text: None,
            block_context: String::new(),
            paragraph_text: String::new(),
            blocks: Vec::new(),
            page_context_preview: String::new(),
            page_context_chars: 0,
            recent_pages_count: store.recent_pages_count(),
            column: ColumnSide::Single,
            is_dual_column: false,
            line_range: (0, 0),
            column_line_count: 0,
            append_mode: store.is_append_mode(),
            auto_stitch_cross_column: store.is_auto_stitch(),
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
        format!("WeRead 陪读助手 v{APP_VERSION} · 监听中 (Alt+点 / Alt+拖 / Alt+Shift+点)"),
        false,
        None::<&str>,
    )?;
    let toggle_item = MenuItem::with_id(
        app,
        TRAY_ID_TOGGLE,
        "暂停 Alt 全局取段/划词",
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
    let append_item = MenuItem::with_id(
        app,
        TRAY_ID_APPEND,
        "叠加模式：已关闭（点击开启单手叠加）",
        true,
        None::<&str>,
    )?;
    let stitch_item = MenuItem::with_id(
        app,
        TRAY_ID_STITCH,
        "跨栏断句续接：已开启（点击关闭）",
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
            &append_item,
            &stitch_item,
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
    if let Ok(mut g) = state.tray_append_item.lock() {
        *g = Some(append_item);
    }
    if let Ok(mut g) = state.tray_stitch_item.lock() {
        *g = Some(stitch_item);
    }

    let state_menu = Arc::clone(state);
    let state_click = Arc::clone(state);

    let icon = tauri::include_image!("icons/32x32.png");

    TrayIconBuilder::new()
        .icon(icon)
        .tooltip(format!(
            "WeRead AI Companion v{APP_VERSION} · Alt+点取段 · Alt+拖划词 · Alt+Shift+点叠加"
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
            TRAY_ID_APPEND => {
                let updated = state_menu.store.lock().ok().and_then(|mut s| {
                    let next = !s.is_append_mode();
                    s.set_append_mode(next);
                    s.latest_selection()
                });
                refresh_tray_labels(&state_menu);
                if let Some(payload) = updated {
                    if let Some(popover) = app.get_webview_window("popover") {
                        let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, &payload);
                    }
                }
            }
            TRAY_ID_STITCH => {
                let updated = state_menu.store.lock().ok().and_then(|mut s| {
                    let next = !s.is_auto_stitch();
                    s.set_auto_stitch(next);
                    s.latest_selection()
                });
                refresh_tray_labels(&state_menu);
                if let Some(payload) = updated {
                    if let Some(popover) = app.get_webview_window("popover") {
                        let _ = popover.emit(window_manager::EVENT_SELECTION_UPDATED, &payload);
                    }
                }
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
    let (gesture_tx, mut gesture_rx) = mpsc::unbounded_channel::<HookGestureEvent>();

    let hook_handle = match input_hook::start_mouse_hook(Arc::clone(&hook_shared), gesture_tx) {
        Ok(handle) => {
            tracing::info!("Global WH_MOUSE_LL Alt+Click/Drag hook installed");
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
        tray_append_item: Mutex::new(None),
        tray_stitch_item: Mutex::new(None),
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

            // Spawn background worker that consumes hook gesture events without blocking WH_MOUSE_LL.
            let worker_app = handle.clone();
            let worker_state = Arc::clone(&state_for_setup);
            let worker_ocr = Arc::clone(&ocr_for_worker);
            tauri::async_runtime::spawn(async move {
                let mut last_action_ts = 0u64;
                while let Some(mut ev) = gesture_rx.recv().await {
                    // Drain any queued bursts, keeping the newest event (coalescing DragPreview).
                    while let Ok(newer) = gesture_rx.try_recv() {
                        ev = newer;
                    }
                    match ev {
                        HookGestureEvent::DragPreview {
                            start_x,
                            start_y,
                            current_x,
                            current_y,
                            ..
                        } => {
                            let scale = capture::monitor_scale_for_point(current_x, current_y);
                            let overlay = window_manager::show_drag_preview_overlay(
                                &worker_app,
                                start_x,
                                start_y,
                                current_x,
                                current_y,
                                scale,
                            );
                            if let Ok(mut store) = worker_state.store.lock() {
                                store.set_latest_overlay(Some(overlay));
                            }
                        }
                        HookGestureEvent::Click { timestamp_ms, .. }
                        | HookGestureEvent::DragSelect { timestamp_ms, .. } => {
                            if timestamp_ms.saturating_sub(last_action_ts) < 120 {
                                continue;
                            }
                            last_action_ts = timestamp_ms;
                            process_gesture_action(
                                ev,
                                worker_app.clone(),
                                Arc::clone(&worker_state),
                                Arc::clone(&worker_ocr),
                            )
                            .await;
                        }
                    }
                }
            });

            Ok(())
        })
        .on_window_event(move |window, event| {
            if window.label() == "popover" {
                match event {
                    WindowEvent::Focused(false) => {
                        let elapsed = now_ms()
                            .saturating_sub(state_for_events.last_shown_ms.load(Ordering::SeqCst));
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
            set_append_mode,
            set_auto_stitch,
            remove_selected_block,
            clear_stacked_blocks,
            set_focus_span,
            hide_companion_windows,
            toggle_hook_enabled,
            set_window_filter_mode,
            adjust_paragraph_lines,
            trigger_demo_selection,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WeRead AI Companion");
}
