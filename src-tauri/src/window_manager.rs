use anyhow::Result;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};

use crate::capture::TargetWindowInfo;
use crate::context_store::{OverlayPayload, SelectionPayload};
use crate::ocr::Rect;
use crate::paragraph_cluster::{ColumnSide, ParagraphHit};

pub const EVENT_SELECTION_UPDATED: &str = "companion://selection";
pub const EVENT_OVERLAY_UPDATED: &str = "companion://overlay";

/// Default logical size for the Popover window when anchoring before user resizes.
pub const DEFAULT_POPOVER_WIDTH_LOGICAL: f64 = 440.0;
pub const DEFAULT_POPOVER_HEIGHT_LOGICAL: f64 = 440.0;
/// Visual padding (in logical CSS pixels) around the highlighted paragraph in the Overlay window.
pub const OVERLAY_PADDING_CSS: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalWindowBox {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Compute the Overlay window's physical screen geometry and CSS-relative highlight rectangles.
pub fn compute_overlay_layout(
    window_origin_phys: (f64, f64),
    hit: &ParagraphHit,
    scale_factor: f64,
) -> (PhysicalWindowBox, OverlayPayload) {
    let scale = scale_factor.max(0.5);
    let pad_phys = (OVERLAY_PADDING_CSS * scale).round();

    let outer_screen = hit
        .paragraph_bbox
        .offset(window_origin_phys.0, window_origin_phys.1);

    let win_x = (outer_screen.x1 - pad_phys).floor();
    let win_y = (outer_screen.y1 - pad_phys).floor();
    let win_w = (outer_screen.width() + pad_phys * 2.0).ceil().max(24.0);
    let win_h = (outer_screen.height() + pad_phys * 2.0).ceil().max(24.0);

    let outer_rect_css = Rect::new(
        (outer_screen.x1 - win_x) / scale,
        (outer_screen.y1 - win_y) / scale,
        (outer_screen.x2 - win_x) / scale,
        (outer_screen.y2 - win_y) / scale,
    );

    let line_rects_css = hit
        .line_bboxes
        .iter()
        .map(|lb| {
            let s = lb.offset(window_origin_phys.0, window_origin_phys.1);
            Rect::new(
                (s.x1 - win_x) / scale,
                (s.y1 - win_y) / scale,
                (s.x2 - win_x) / scale,
                (s.y2 - win_y) / scale,
            )
        })
        .collect();

    let phys_box = PhysicalWindowBox {
        x: win_x as i32,
        y: win_y as i32,
        width: win_w as u32,
        height: win_h as u32,
    };

    let payload = OverlayPayload {
        visible: true,
        padding_css: OVERLAY_PADDING_CSS,
        line_rects_css,
        outer_rect_css,
    };

    (phys_box, payload)
}

/// Compute a non-overflowing physical top-left anchor position for the Popover window
/// inside the monitor's WorkArea (never clipped by screen edges or taskbar).
pub fn compute_popover_anchor(
    paragraph_screen_phys: Rect,
    work_area_phys: Rect,
    popover_size_phys: (f64, f64),
    scale_factor: f64,
    column: ColumnSide,
) -> (i32, i32) {
    let scale = scale_factor.max(0.5);
    let gap = (16.0 * scale).round();
    let margin = (12.0 * scale).round();
    let (pop_w, pop_h) = popover_size_phys;

    let min_x = work_area_phys.x1 + margin;
    let max_x = (work_area_phys.x2 - margin - pop_w).max(min_x);
    let min_y = work_area_phys.y1 + margin;
    let max_y = (work_area_phys.y2 - margin - pop_h).max(min_y);

    let fits = |x: f64, y: f64| -> bool {
        x >= min_x
            && x + pop_w <= work_area_phys.x2 - margin
            && y >= min_y
            && y + pop_h <= work_area_phys.y2 - margin
    };

    // Candidate placements in physical pixels:
    let right_cand = (
        paragraph_screen_phys.x2 + gap,
        paragraph_screen_phys.y1.clamp(min_y, max_y),
    );
    let left_cand = (
        paragraph_screen_phys.x1 - gap - pop_w,
        paragraph_screen_phys.y1.clamp(min_y, max_y),
    );
    let below_cand = (
        paragraph_screen_phys.x1.clamp(min_x, max_x),
        paragraph_screen_phys.y2 + gap,
    );
    let above_cand = (
        paragraph_screen_phys.x1.clamp(min_x, max_x),
        paragraph_screen_phys.y1 - gap - pop_h,
    );

    // Prefer opposite side of the column so the highlighted paragraph stays completely visible.
    let order = match column {
        ColumnSide::Left => [right_cand, below_cand, above_cand, left_cand],
        ColumnSide::Right => [left_cand, below_cand, above_cand, right_cand],
        ColumnSide::Single => [right_cand, left_cand, below_cand, above_cand],
    };

    for (cx, cy) in order {
        if fits(cx, cy) {
            return (cx.round() as i32, cy.round() as i32);
        }
    }

    // Fallback: clamp preferred placement strictly within the monitor WorkArea.
    let (fx, fy) = order[0];
    (
        fx.clamp(min_x, max_x).round() as i32,
        fy.clamp(min_y, max_y).round() as i32,
    )
}

/// Configure the Overlay window as click-through and non-activating (`WS_EX_NOACTIVATE`).
pub fn configure_overlay_window(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_ignore_cursor_events(true);
        let _ = overlay.set_always_on_top(true);
        let _ = overlay.set_skip_taskbar(true);

        #[cfg(windows)]
        if let Ok(hwnd) = overlay.hwnd() {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
            };
            unsafe {
                let win_hwnd = HWND(hwnd.0);
                let ex = GetWindowLongPtrW(win_hwnd, GWL_EXSTYLE);
                let next = ex
                    | (WS_EX_NOACTIVATE.0 as isize)
                    | (WS_EX_TOOLWINDOW.0 as isize)
                    | (WS_EX_TRANSPARENT.0 as isize);
                let _ = SetWindowLongPtrW(win_hwnd, GWL_EXSTYLE, next);
            }
        }
    }
}

/// Position and show the transparent click-through Overlay over the matched paragraph
/// without stealing focus from the Popover or target reading application.
pub fn show_overlay_for_hit(
    app: &AppHandle,
    window_info: &TargetWindowInfo,
    hit: &ParagraphHit,
) -> Result<OverlayPayload> {
    let (phys_box, payload) = compute_overlay_layout(
        (window_info.window_rect.x1, window_info.window_rect.y1),
        hit,
        window_info.scale_factor,
    );

    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_ignore_cursor_events(true);
        // Set position first so Windows resolves the target monitor's DPI before sizing.
        let _ = overlay.set_position(PhysicalPosition::new(phys_box.x, phys_box.y));
        let _ = overlay.set_size(PhysicalSize::new(phys_box.width, phys_box.height));
        let _ = overlay.emit(EVENT_OVERLAY_UPDATED, &payload);

        #[cfg(windows)]
        {
            if let Ok(hwnd) = overlay.hwnd() {
                use windows::Win32::Foundation::HWND;
                use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
                unsafe {
                    let _ = ShowWindow(HWND(hwnd.0), SW_SHOWNOACTIVATE);
                }
            } else {
                let _ = overlay.show();
            }
        }
        #[cfg(not(windows))]
        {
            let _ = overlay.show();
        }
    }

    Ok(payload)
}

/// Hide the Overlay highlight window.
pub fn hide_overlay(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let empty = OverlayPayload {
            visible: false,
            padding_css: OVERLAY_PADDING_CSS,
            line_rects_css: Vec::new(),
            outer_rect_css: Rect::new(0.0, 0.0, 0.0, 0.0),
        };
        let _ = overlay.emit(EVENT_OVERLAY_UPDATED, &empty);
        let _ = overlay.hide();
    }
}

/// Show and anchor the Popover window near the matched paragraph (or keep position if pinned).
pub fn show_popover_with_payload(
    app: &AppHandle,
    payload: &SelectionPayload,
    anchor_phys: Option<(i32, i32)>,
    pinned: bool,
) {
    if let Some(popover) = app.get_webview_window("popover") {
        let is_visible = popover.is_visible().unwrap_or(false);
        if let Some((ax, ay)) = anchor_phys {
            if !pinned || !is_visible {
                let _ = popover.set_position(PhysicalPosition::new(ax, ay));
            }
        }
        let _ = popover.emit(EVENT_SELECTION_UPDATED, payload);
        let _ = popover.show();
        let _ = popover.set_focus();
    }
}

/// Measure current physical size of the Popover window (falling back to scaled defaults).
pub fn current_popover_physical_size(app: &AppHandle, scale_factor: f64) -> (f64, f64) {
    if let Some(popover) = app.get_webview_window("popover") {
        if let Ok(sz) = popover.outer_size() {
            if sz.width >= 200 && sz.height >= 160 {
                return (sz.width as f64, sz.height as f64);
            }
        }
    }
    let scale = scale_factor.max(0.5);
    (
        DEFAULT_POPOVER_WIDTH_LOGICAL * scale,
        DEFAULT_POPOVER_HEIGHT_LOGICAL * scale,
    )
}

/// Hide both Overlay and Popover windows.
pub fn hide_all_windows(app: &AppHandle) {
    hide_overlay(app);
    if let Some(popover) = app.get_webview_window("popover") {
        let _ = popover.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_prefers_opposite_column_and_stays_inside_work_area() {
        let work_area = Rect::new(0.0, 0.0, 1920.0, 1040.0);
        let pop_size = (DEFAULT_POPOVER_WIDTH_LOGICAL, DEFAULT_POPOVER_HEIGHT_LOGICAL);

        // Left column paragraph -> should anchor to its right
        let left_para = Rect::new(100.0, 200.0, 820.0, 340.0);
        let (x, y) = compute_popover_anchor(left_para, work_area, pop_size, 1.0, ColumnSide::Left);
        assert!(x >= 820, "expected popover on right of left paragraph, got x={x}");
        assert!(x as f64 + pop_size.0 <= work_area.x2);
        assert!(y >= 0 && y as f64 + pop_size.1 <= work_area.y2);

        // Right column paragraph -> should anchor to its left
        let right_para = Rect::new(1020.0, 200.0, 1800.0, 340.0);
        let (rx, ry) =
            compute_popover_anchor(right_para, work_area, pop_size, 1.0, ColumnSide::Right);
        assert!(
            rx as f64 + pop_size.0 <= 1020.0,
            "expected popover on left of right paragraph, got rx={rx}"
        );
        assert!(rx >= 0 && ry >= 0 && ry as f64 + pop_size.1 <= work_area.y2);
    }

    #[test]
    fn popover_never_overflows_bottom_right_corner_on_high_dpi() {
        // 150% DPI monitor (2880x1740 physical work area)
        let work_area = Rect::new(0.0, 0.0, 2880.0, 1740.0);
        let scale = 1.5;
        let pop_size = (
            DEFAULT_POPOVER_WIDTH_LOGICAL * scale,
            DEFAULT_POPOVER_HEIGHT_LOGICAL * scale,
        );
        // Paragraph tucked right into the bottom-right corner
        let corner_para = Rect::new(2200.0, 1500.0, 2850.0, 1710.0);

        let (x, y) =
            compute_popover_anchor(corner_para, work_area, pop_size, scale, ColumnSide::Right);
        assert!(x as f64 >= work_area.x1);
        assert!(y as f64 >= work_area.y1);
        assert!(x as f64 + pop_size.0 <= work_area.x2);
        assert!(y as f64 + pop_size.1 <= work_area.y2);
    }

    #[test]
    fn overlay_layout_converts_physical_bbox_to_css_coordinates() {
        let hit = ParagraphHit {
            column: ColumnSide::Left,
            paragraph_text: "测试段落".into(),
            paragraph_bbox: Rect::new(100.0, 200.0, 500.0, 280.0),
            line_bboxes: vec![
                Rect::new(100.0, 200.0, 500.0, 236.0),
                Rect::new(100.0, 244.0, 420.0, 280.0),
            ],
            line_range: (0, 1),
            column_line_count: 5,
            hit_line_index: 0,
        };
        let (phys_box, payload) = compute_overlay_layout((300.0, 100.0), &hit, 1.5);
        // Screen outer x1 = 300+100 = 400, pad_phys = 15 -> win_x = 385
        assert_eq!(phys_box.x, 385);
        assert_eq!(phys_box.y, 285);
        assert!((payload.outer_rect_css.x1 - OVERLAY_PADDING_CSS).abs() < 1e-6);
        assert!((payload.outer_rect_css.y1 - OVERLAY_PADDING_CSS).abs() < 1e-6);
        assert_eq!(payload.line_rects_css.len(), 2);
    }
}
