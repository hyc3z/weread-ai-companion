use anyhow::Result;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};

use crate::capture::TargetWindowInfo;
use crate::context_store::{
    OverlayBlock, OverlayPayload, SelectedBlock, SelectionMode, SelectionPayload,
};
use crate::ocr::Rect;
use crate::paragraph_cluster::{ColumnSide, ParagraphHit};

pub const EVENT_SELECTION_UPDATED: &str = "companion://selection";
pub const EVENT_OVERLAY_UPDATED: &str = "companion://overlay";

/// Default logical size for the Popover window when anchoring before user resizes.
pub const DEFAULT_POPOVER_WIDTH_LOGICAL: f64 = 440.0;
pub const DEFAULT_POPOVER_HEIGHT_LOGICAL: f64 = 440.0;
/// Visual padding (in logical CSS pixels) around the highlighted regions in the Overlay window.
pub const OVERLAY_PADDING_CSS: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalWindowBox {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Compute the Overlay window's physical screen geometry and CSS-relative highlight rectangles
/// for a single `ParagraphHit` (convenience wrapper over `compute_multi_overlay_layout`).
pub fn compute_overlay_layout(
    window_origin_phys: (f64, f64),
    hit: &ParagraphHit,
    scale_factor: f64,
) -> (PhysicalWindowBox, OverlayPayload) {
    let block = SelectedBlock {
        block_id: 1,
        page_rev: 1,
        on_current_page: true,
        column: hit.column,
        line_range: hit.line_range,
        column_line_count: hit.column_line_count,
        hit_line_index: hit.hit_line_index,
        paragraph_text: hit.paragraph_text.clone(),
        paragraph_bbox: hit.paragraph_bbox,
        line_bboxes: hit.line_bboxes.clone(),
        is_auto_stitched: false,
    };
    compute_multi_overlay_layout(
        window_origin_phys,
        &[block],
        &[],
        SelectionMode::Paragraph,
        scale_factor,
    )
    .expect("single valid ParagraphHit always yields an overlay layout")
}

/// Compute the Overlay window's physical screen geometry and CSS-relative highlight rectangles
/// covering the bounding union of all current-page `blocks` and `focus_rects_img`.
pub fn compute_multi_overlay_layout(
    window_origin_phys: (f64, f64),
    blocks: &[SelectedBlock],
    focus_rects_img: &[Rect],
    mode: SelectionMode,
    scale_factor: f64,
) -> Option<(PhysicalWindowBox, OverlayPayload)> {
    let (ox, oy) = window_origin_phys;
    let current_blocks: Vec<&SelectedBlock> =
        blocks.iter().filter(|b| b.on_current_page).collect();

    let mut union_screen: Option<Rect> = None;
    for blk in &current_blocks {
        let s = blk.paragraph_bbox.offset(ox, oy);
        union_screen = Some(match union_screen {
            Some(acc) => acc.union(&s),
            None => s,
        });
    }
    for fr in focus_rects_img {
        let s = fr.offset(ox, oy);
        union_screen = Some(match union_screen {
            Some(acc) => acc.union(&s),
            None => s,
        });
    }

    let union_screen = union_screen?;
    let scale = scale_factor.max(0.5);
    let pad_phys = (OVERLAY_PADDING_CSS * scale).round();

    let win_x = (union_screen.x1 - pad_phys).floor();
    let win_y = (union_screen.y1 - pad_phys).floor();
    let win_w = (union_screen.width() + pad_phys * 2.0).ceil().max(24.0);
    let win_h = (union_screen.height() + pad_phys * 2.0).ceil().max(24.0);

    let to_css = |r: &Rect| -> Rect {
        let s = r.offset(ox, oy);
        Rect::new(
            (s.x1 - win_x) / scale,
            (s.y1 - win_y) / scale,
            (s.x2 - win_x) / scale,
            (s.y2 - win_y) / scale,
        )
    };

    let mut overlay_blocks = Vec::with_capacity(current_blocks.len());
    let mut flat_lines = Vec::new();
    for blk in &current_blocks {
        let line_rects_css: Vec<Rect> = blk.line_bboxes.iter().map(&to_css).collect();
        flat_lines.extend_from_slice(&line_rects_css);
        overlay_blocks.push(OverlayBlock {
            block_id: blk.block_id,
            column: blk.column,
            is_auto_stitched: blk.is_auto_stitched,
            outer_rect_css: to_css(&blk.paragraph_bbox),
            line_rects_css,
        });
    }

    let focus_rects_css: Vec<Rect> = focus_rects_img.iter().map(&to_css).collect();
    let outer_rect_css = Rect::new(
        (union_screen.x1 - win_x) / scale,
        (union_screen.y1 - win_y) / scale,
        (union_screen.x2 - win_x) / scale,
        (union_screen.y2 - win_y) / scale,
    );

    let phys_box = PhysicalWindowBox {
        x: win_x as i32,
        y: win_y as i32,
        width: win_w as u32,
        height: win_h as u32,
    };

    let payload = OverlayPayload {
        visible: true,
        mode,
        padding_css: OVERLAY_PADDING_CSS,
        blocks: overlay_blocks,
        focus_rects_css,
        drag_preview_rect_css: None,
        line_rects_css: flat_lines,
        outer_rect_css,
    };

    Some((phys_box, payload))
}

/// Compute Overlay window geometry and payload for a live `Alt + Drag` selection preview box.
pub fn compute_drag_preview_layout(
    start_x: i32,
    start_y: i32,
    current_x: i32,
    current_y: i32,
    scale_factor: f64,
) -> (PhysicalWindowBox, OverlayPayload) {
    let scale = scale_factor.max(0.5);
    let pad_phys = (OVERLAY_PADDING_CSS * scale).round();
    let min_span = (14.0 * scale).round();

    let mut x1 = start_x.min(current_x) as f64;
    let mut x2 = start_x.max(current_x) as f64;
    let mut y1 = start_y.min(current_y) as f64;
    let mut y2 = start_y.max(current_y) as f64;

    // Ensure near-horizontal single-line drags still show a clearly visible band.
    if (x2 - x1) < min_span {
        let mid = (x1 + x2) * 0.5;
        x1 = mid - min_span * 0.5;
        x2 = mid + min_span * 0.5;
    }
    if (y2 - y1) < min_span {
        let mid = (y1 + y2) * 0.5;
        y1 = mid - min_span * 0.5;
        y2 = mid + min_span * 0.5;
    }

    let win_x = (x1 - pad_phys).floor();
    let win_y = (y1 - pad_phys).floor();
    let win_w = ((x2 - x1) + pad_phys * 2.0).ceil().max(24.0);
    let win_h = ((y2 - y1) + pad_phys * 2.0).ceil().max(24.0);

    let drag_rect_css = Rect::new(
        (x1 - win_x) / scale,
        (y1 - win_y) / scale,
        (x2 - win_x) / scale,
        (y2 - win_y) / scale,
    );

    let phys_box = PhysicalWindowBox {
        x: win_x as i32,
        y: win_y as i32,
        width: win_w as u32,
        height: win_h as u32,
    };

    let payload = OverlayPayload {
        visible: true,
        mode: SelectionMode::Span,
        padding_css: OVERLAY_PADDING_CSS,
        blocks: Vec::new(),
        focus_rects_css: Vec::new(),
        drag_preview_rect_css: Some(drag_rect_css),
        line_rects_css: Vec::new(),
        outer_rect_css: drag_rect_css,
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

fn apply_overlay_window(app: &AppHandle, phys_box: PhysicalWindowBox, payload: &OverlayPayload) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_ignore_cursor_events(true);
        // Set position first so Windows resolves the target monitor's DPI before sizing.
        let _ = overlay.set_position(PhysicalPosition::new(phys_box.x, phys_box.y));
        let _ = overlay.set_size(PhysicalSize::new(phys_box.width, phys_box.height));
        let _ = overlay.emit(EVENT_OVERLAY_UPDATED, payload);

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
}

/// Position and show the transparent click-through Overlay over a single matched paragraph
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
    apply_overlay_window(app, phys_box, &payload);
    Ok(payload)
}

/// Position and show the transparent click-through Overlay over multiple stacked/stitched blocks
/// and optional focused word/sentence rectangles on the current page.
/// Hides the Overlay and returns `Ok(None)` when no active block belongs to the current page.
pub fn show_overlay_for_selection(
    app: &AppHandle,
    window_info: &TargetWindowInfo,
    blocks: &[SelectedBlock],
    focus_rects_img: &[Rect],
    mode: SelectionMode,
) -> Result<Option<OverlayPayload>> {
    let Some((phys_box, payload)) = compute_multi_overlay_layout(
        (window_info.window_rect.x1, window_info.window_rect.y1),
        blocks,
        focus_rects_img,
        mode,
        window_info.scale_factor,
    ) else {
        hide_overlay(app);
        return Ok(None);
    };

    apply_overlay_window(app, phys_box, &payload);
    Ok(Some(payload))
}

/// Show a lightweight live translucent selection box during `Alt + Left Drag`.
pub fn show_drag_preview_overlay(
    app: &AppHandle,
    start_x: i32,
    start_y: i32,
    current_x: i32,
    current_y: i32,
    scale_factor: f64,
) -> OverlayPayload {
    let (phys_box, payload) =
        compute_drag_preview_layout(start_x, start_y, current_x, current_y, scale_factor);
    apply_overlay_window(app, phys_box, &payload);
    payload
}

/// Hide the Overlay highlight window.
pub fn hide_overlay(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let empty = OverlayPayload {
            visible: false,
            mode: SelectionMode::Paragraph,
            padding_css: OVERLAY_PADDING_CSS,
            blocks: Vec::new(),
            focus_rects_css: Vec::new(),
            drag_preview_rect_css: None,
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
        assert_eq!(payload.blocks.len(), 1);
    }

    #[test]
    fn multi_block_and_focus_span_overlay_layout_covers_union_on_high_dpi() {
        let off_page_block = SelectedBlock {
            block_id: 1,
            page_rev: 1,
            on_current_page: false,
            column: ColumnSide::Left,
            line_range: (0, 0),
            column_line_count: 5,
            hit_line_index: 0,
            paragraph_text: "前页保留段落".into(),
            paragraph_bbox: Rect::new(10.0, 10.0, 200.0, 40.0),
            line_bboxes: vec![Rect::new(10.0, 10.0, 200.0, 40.0)],
            is_auto_stitched: false,
        };
        let left_block = SelectedBlock {
            block_id: 2,
            page_rev: 2,
            on_current_page: true,
            column: ColumnSide::Left,
            line_range: (4, 5),
            column_line_count: 6,
            hit_line_index: 5,
            paragraph_text: "左栏末段内容".into(),
            paragraph_bbox: Rect::new(80.0, 500.0, 520.0, 580.0),
            line_bboxes: vec![
                Rect::new(80.0, 500.0, 520.0, 534.0),
                Rect::new(80.0, 546.0, 520.0, 580.0),
            ],
            is_auto_stitched: false,
        };
        let right_block = SelectedBlock {
            block_id: 3,
            page_rev: 2,
            on_current_page: true,
            column: ColumnSide::Right,
            line_range: (0, 1),
            column_line_count: 6,
            hit_line_index: 0,
            paragraph_text: "右栏续接段内容。".into(),
            paragraph_bbox: Rect::new(680.0, 100.0, 1120.0, 180.0),
            line_bboxes: vec![
                Rect::new(680.0, 100.0, 1120.0, 134.0),
                Rect::new(680.0, 146.0, 960.0, 180.0),
            ],
            is_auto_stitched: true,
        };
        let focus_rects = vec![
            Rect::new(260.0, 546.0, 520.0, 580.0),
            Rect::new(680.0, 100.0, 920.0, 134.0),
        ];

        // 150% DPI scaling with window origin (100, 50)
        let (phys_box, payload) = compute_multi_overlay_layout(
            (100.0, 50.0),
            &[off_page_block, left_block, right_block],
            &focus_rects,
            SelectionMode::Span,
            1.5,
        )
        .expect("should compute multi-block layout");

        // Off-page block must be excluded from Overlay blocks and union geometry.
        assert_eq!(payload.blocks.len(), 2);
        assert_eq!(payload.mode, SelectionMode::Span);
        assert_eq!(payload.focus_rects_css.len(), 2);

        // Union spans x=[180..1220], y=[150..630] in screen coords; pad_phys = 15.
        assert_eq!(phys_box.x, 165);
        assert_eq!(phys_box.y, 135);
        assert_eq!(phys_box.width, 1070);
        assert_eq!(phys_box.height, 510);

        // Verify left block CSS coordinates relative to win_x=165, win_y=135 at scale=1.5
        let b_left = &payload.blocks[0];
        assert!((b_left.outer_rect_css.x1 - 10.0).abs() < 1e-6); // (180 - 165) / 1.5 = 10
        assert!((b_left.outer_rect_css.y1 - 276.666666).abs() < 1e-3); // (550 - 135) / 1.5
        // Verify right block & focus rect CSS coordinates
        let b_right = &payload.blocks[1];
        assert!(b_right.is_auto_stitched);
        assert!((b_right.outer_rect_css.y1 - 10.0).abs() < 1e-6); // (150 - 135) / 1.5 = 10
        assert!((payload.focus_rects_css[1].x1 - (780.0 - 165.0) / 1.5).abs() < 1e-6);
    }

    #[test]
    fn drag_preview_layout_enforces_minimum_visible_band_at_high_dpi() {
        // Horizontal drag with dy=0 at 200% DPI should still produce a visible vertical band.
        let (phys_box, payload) = compute_drag_preview_layout(400, 300, 620, 300, 2.0);
        assert!(payload.visible);
        let drag = payload.drag_preview_rect_css.expect("drag preview rect");
        assert!(drag.width() >= 109.0);
        assert!(drag.height() >= 13.5);
        assert!(phys_box.height >= 40);
    }
}
