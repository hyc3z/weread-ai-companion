use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::capture::{CaptureMethod, FrameFingerprint, TargetWindowInfo};
use crate::ocr::Rect;
use crate::paragraph_cluster::{
    compose_blocks_text, ClusterConfig, ColumnSide, PageIndex, ParagraphHit, SpanHit,
};

const MAX_RECENT_PAGES: usize = 3;
/// Mean Absolute Difference threshold on the 64x64 content fingerprint for same-page cache hits.
pub const SAME_PAGE_MAD_THRESHOLD: f64 = 2.5;

#[derive(Debug, Clone)]
pub struct CachedPage {
    pub hwnd: isize,
    pub fingerprint: FrameFingerprint,
    pub window: TargetWindowInfo,
    pub page_index: PageIndex,
    pub ocr_engine: String,
    pub capture_method: CaptureMethod,
}

/// Active selection granularity: whole paragraph(s) or a focused word/sentence span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    Paragraph,
    Span,
}

/// One paragraph block tracked inside a single- or multi-block selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectedBlock {
    pub block_id: u64,
    /// Monotonic page revision identifying which captured page this block belongs to.
    pub page_rev: u64,
    pub on_current_page: bool,
    pub column: ColumnSide,
    pub line_range: (usize, usize),
    pub column_line_count: usize,
    pub hit_line_index: usize,
    pub paragraph_text: String,
    pub paragraph_bbox: Rect,
    pub line_bboxes: Vec<Rect>,
    pub is_auto_stitched: bool,
}

/// Compact metadata for each block rendered as a chip in the Popover UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedBlockSummary {
    pub block_id: u64,
    pub column: ColumnSide,
    pub line_range: (usize, usize),
    pub column_line_count: usize,
    pub preview: String,
    pub char_count: usize,
    pub on_current_page: bool,
    pub is_auto_stitched: bool,
}

/// Payload pushed to the Popover frontend whenever a selection is matched or updated.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectionPayload {
    pub id: u64,
    pub status: SelectionStatus,
    pub message: Option<String>,
    /// Selection granularity: `paragraph` or `span`.
    pub selection_mode: SelectionMode,
    /// Layer 1: focused word/sentence text when `selection_mode == SelectionMode::Span`.
    pub focus_text: Option<String>,
    /// Layer 2: full merged paragraph / stacked-block context.
    pub block_context: String,
    /// Kept synchronized with `block_context` for compatibility.
    pub paragraph_text: String,
    /// Stacked/stitched blocks composing `block_context`.
    pub blocks: Vec<SelectedBlockSummary>,
    /// Layer 3: full current page reading-order context preview & char count.
    pub page_context_preview: String,
    pub page_context_chars: usize,
    /// Layer 4: sliding recent-page memory count.
    pub recent_pages_count: usize,
    pub column: ColumnSide,
    pub is_dual_column: bool,
    pub line_range: (usize, usize),
    pub column_line_count: usize,
    /// Whether ordinary `Alt + Left Click` appends blocks instead of replacing.
    pub append_mode: bool,
    /// Whether cross-column broken-sentence auto-stitching is enabled.
    pub auto_stitch_cross_column: bool,
    pub window_title: String,
    pub process_name: String,
    pub ocr_engine: String,
    pub capture_method: String,
    pub cache_hit: bool,
    pub capture_ms: u64,
    pub ocr_ms: u64,
    pub pinned: bool,
    pub possibly_elevated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionStatus {
    Loading,
    Matched,
    NoTextHit,
    Error,
}

/// Highlight geometry for a single active block on the current page (in Overlay CSS pixels).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayBlock {
    pub block_id: u64,
    pub column: ColumnSide,
    pub is_auto_stitched: bool,
    pub outer_rect_css: Rect,
    pub line_rects_css: Vec<Rect>,
}

/// Payload pushed to the transparent click-through Overlay window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayPayload {
    pub visible: bool,
    pub mode: SelectionMode,
    /// Outer padding in CSS pixels around the merged bounding union.
    pub padding_css: f64,
    /// Multi-block highlight regions relative to the Overlay window top-left (in CSS pixels).
    pub blocks: Vec<OverlayBlock>,
    /// Focused word/sentence highlight boxes in `span` mode (in CSS pixels).
    pub focus_rects_css: Vec<Rect>,
    /// Live translucent selection rectangle while `Alt + Drag` is in progress (in CSS pixels).
    pub drag_preview_rect_css: Option<Rect>,
    /// Flattened per-line highlight boxes kept for compatibility (in CSS pixels).
    pub line_rects_css: Vec<Rect>,
    /// Merged outer bounding box relative to the Overlay window top-left (in CSS pixels).
    pub outer_rect_css: Rect,
}

fn short_block_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.trim().chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Holds the active page index, same-page cache, multi-block/span selection, and sliding recent-page buffer.
pub struct ContextStore {
    current_page: Option<CachedPage>,
    current_page_rev: u64,
    selected_blocks: Vec<SelectedBlock>,
    active_block_id: Option<u64>,
    selection_mode: SelectionMode,
    focus_text: Option<String>,
    focus_rects: Vec<Rect>,
    append_mode: bool,
    auto_stitch_cross_column: bool,
    recent_pages: VecDeque<String>,
    latest_selection: Option<SelectionPayload>,
    latest_overlay: Option<OverlayPayload>,
    pinned: bool,
    seq: u64,
    next_block_id: u64,
    pub cluster_config: ClusterConfig,
}

impl Default for ContextStore {
    fn default() -> Self {
        Self {
            current_page: None,
            current_page_rev: 0,
            selected_blocks: Vec::new(),
            active_block_id: None,
            selection_mode: SelectionMode::Paragraph,
            focus_text: None,
            focus_rects: Vec::new(),
            append_mode: false,
            auto_stitch_cross_column: true,
            recent_pages: VecDeque::with_capacity(MAX_RECENT_PAGES + 1),
            latest_selection: None,
            latest_overlay: None,
            pinned: false,
            seq: 0,
            next_block_id: 0,
            cluster_config: ClusterConfig::default(),
        }
    }
}

impl ContextStore {
    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn alloc_block_id(&mut self) -> u64 {
        self.next_block_id += 1;
        self.next_block_id
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_pinned(&mut self, pinned: bool) {
        self.pinned = pinned;
        if let Some(sel) = &mut self.latest_selection {
            sel.pinned = pinned;
        }
    }

    pub fn is_append_mode(&self) -> bool {
        self.append_mode
    }

    pub fn set_append_mode(&mut self, enabled: bool) {
        self.append_mode = enabled;
        if let Some(sel) = &mut self.latest_selection {
            sel.append_mode = enabled;
        }
    }

    pub fn is_auto_stitch(&self) -> bool {
        self.auto_stitch_cross_column
    }

    pub fn set_auto_stitch(&mut self, enabled: bool) {
        self.auto_stitch_cross_column = enabled;
        if let Some(sel) = &mut self.latest_selection {
            sel.auto_stitch_cross_column = enabled;
        }
    }

    pub fn selection_mode(&self) -> SelectionMode {
        self.selection_mode
    }

    pub fn selected_blocks(&self) -> &[SelectedBlock] {
        &self.selected_blocks
    }

    pub fn current_page_blocks(&self) -> Vec<SelectedBlock> {
        self.selected_blocks
            .iter()
            .filter(|b| b.on_current_page)
            .cloned()
            .collect()
    }

    pub fn focus_text(&self) -> Option<&str> {
        self.focus_text.as_deref()
    }

    pub fn focus_rects(&self) -> &[Rect] {
        &self.focus_rects
    }

    pub fn composed_block_context(&self) -> String {
        let texts: Vec<&str> = self
            .selected_blocks
            .iter()
            .map(|b| b.paragraph_text.as_str())
            .collect();
        compose_blocks_text(&texts)
    }

    pub fn block_summaries(&self) -> Vec<SelectedBlockSummary> {
        self.selected_blocks
            .iter()
            .map(|b| SelectedBlockSummary {
                block_id: b.block_id,
                column: b.column,
                line_range: b.line_range,
                column_line_count: b.column_line_count,
                preview: short_block_preview(&b.paragraph_text, 14),
                char_count: b.paragraph_text.chars().count(),
                on_current_page: b.on_current_page,
                is_auto_stitched: b.is_auto_stitched,
            })
            .collect()
    }

    /// Return the currently focused block on the current page (used for line adjustment & anchoring).
    pub fn active_current_page_block(&self) -> Option<&SelectedBlock> {
        if let Some(id) = self.active_block_id {
            if let Some(found) = self
                .selected_blocks
                .iter()
                .find(|b| b.block_id == id && b.on_current_page)
            {
                return Some(found);
            }
        }
        self.selected_blocks
            .iter()
            .rev()
            .find(|b| b.on_current_page)
    }

    pub fn recent_pages_count(&self) -> usize {
        self.recent_pages.len()
    }

    pub fn recent_pages(&self) -> Vec<String> {
        self.recent_pages.iter().cloned().collect()
    }

    pub fn latest_selection(&self) -> Option<SelectionPayload> {
        self.latest_selection.clone()
    }

    pub fn set_latest_selection(&mut self, payload: SelectionPayload) {
        self.latest_selection = Some(payload);
    }

    pub fn latest_overlay(&self) -> Option<OverlayPayload> {
        self.latest_overlay.clone()
    }

    pub fn set_latest_overlay(&mut self, payload: Option<OverlayPayload>) {
        self.latest_overlay = payload;
    }

    pub fn current_page(&self) -> Option<&CachedPage> {
        self.current_page.as_ref()
    }

    /// Check if the incoming frame matches the currently cached page (same HWND + similar fingerprint).
    pub fn is_same_cached_page(&self, hwnd: isize, fingerprint: &FrameFingerprint) -> bool {
        let Some(cached) = &self.current_page else {
            return false;
        };
        cached.hwnd == hwnd
            && cached
                .fingerprint
                .is_same_page(fingerprint, SAME_PAGE_MAD_THRESHOLD)
    }

    /// Update only the window geometry on a same-page cache hit (in case window moved slightly).
    pub fn update_cached_window_info(&mut self, window: TargetWindowInfo) {
        if let Some(cached) = &mut self.current_page {
            cached.window = window;
        }
    }

    /// Store a newly OCR'd page, archiving the previous page's full text into `recent_pages`
    /// and marking any previously stacked blocks as `on_current_page = false`.
    pub fn set_current_page(&mut self, page: CachedPage) {
        if let Some(prev) = self.current_page.take() {
            let trimmed = prev.page_index.page_context.trim();
            if !trimmed.is_empty() && trimmed != page.page_index.page_context.trim() {
                self.recent_pages.push_back(trimmed.to_string());
                while self.recent_pages.len() > MAX_RECENT_PAGES {
                    self.recent_pages.pop_front();
                }
            }
        }
        self.current_page_rev += 1;
        for blk in &mut self.selected_blocks {
            blk.on_current_page = false;
        }
        self.focus_rects.clear();
        self.current_page = Some(page);
    }

    /// Resolve a window-relative click point against the currently cached page (single-replace mode).
    pub fn hit_current_page(&mut self, rx: f64, ry: f64) -> Option<ParagraphHit> {
        let blocks = self.select_at_point(rx, ry, false)?;
        let active = self.active_current_page_block().or_else(|| blocks.last())?;
        Some(ParagraphHit {
            column: active.column,
            paragraph_text: active.paragraph_text.clone(),
            paragraph_bbox: active.paragraph_bbox,
            line_bboxes: active.line_bboxes.clone(),
            line_range: active.line_range,
            column_line_count: active.column_line_count,
            hit_line_index: active.hit_line_index,
        })
    }

    /// Resolve a click point `(rx, ry)` into one or more paragraph blocks (with optional
    /// cross-column auto-stitching), either replacing or appending to `selected_blocks`.
    pub fn select_at_point(&mut self, rx: f64, ry: f64, append: bool) -> Option<Vec<SelectedBlock>> {
        let hits = self
            .current_page
            .as_ref()?
            .page_index
            .hit_paragraph_blocks(rx, ry, &self.cluster_config, self.auto_stitch_cross_column)?;

        self.selection_mode = SelectionMode::Paragraph;
        self.focus_text = None;
        self.focus_rects.clear();

        if !append {
            self.selected_blocks.clear();
            self.active_block_id = None;
        }

        let page_rev = self.current_page_rev;
        let mut primary_id: Option<u64> = None;
        let mut last_touched_id: Option<u64> = None;

        for (hit, is_auto_stitched) in hits {
            // Avoid duplicating an identical block on the current page; focus it instead.
            if let Some(existing) = self.selected_blocks.iter().find(|b| {
                b.on_current_page && b.column == hit.column && b.line_range == hit.line_range
            }) {
                let id = existing.block_id;
                last_touched_id = Some(id);
                if !is_auto_stitched {
                    primary_id = Some(id);
                }
                continue;
            }

            let block_id = self.alloc_block_id();
            let block = SelectedBlock {
                block_id,
                page_rev,
                on_current_page: true,
                column: hit.column,
                line_range: hit.line_range,
                column_line_count: hit.column_line_count,
                hit_line_index: hit.hit_line_index,
                paragraph_text: hit.paragraph_text,
                paragraph_bbox: hit.paragraph_bbox,
                line_bboxes: hit.line_bboxes,
                is_auto_stitched,
            };
            self.selected_blocks.push(block);
            last_touched_id = Some(block_id);
            if !is_auto_stitched {
                primary_id = Some(block_id);
            }
        }

        self.active_block_id = primary_id.or(last_touched_id);
        Some(self.selected_blocks.clone())
    }

    /// Resolve a reading-flow drag selection (`Alt + Drag`) into `Span` mode, keeping the
    /// complete surrounding natural paragraph(s) as `selected_blocks` (`block_context`).
    pub fn select_span(
        &mut self,
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
    ) -> Option<SpanHit> {
        let span = self.current_page.as_ref()?.page_index.hit_span(
            start_x,
            start_y,
            end_x,
            end_y,
            &self.cluster_config,
            self.auto_stitch_cross_column,
        )?;

        self.selected_blocks.clear();
        let page_rev = self.current_page_rev;
        let mut primary_id: Option<u64> = None;

        for (hit, is_auto_stitched) in &span.blocks {
            let block_id = self.alloc_block_id();
            self.selected_blocks.push(SelectedBlock {
                block_id,
                page_rev,
                on_current_page: true,
                column: hit.column,
                line_range: hit.line_range,
                column_line_count: hit.column_line_count,
                hit_line_index: hit.hit_line_index,
                paragraph_text: hit.paragraph_text.clone(),
                paragraph_bbox: hit.paragraph_bbox,
                line_bboxes: hit.line_bboxes.clone(),
                is_auto_stitched: *is_auto_stitched,
            });
            if !*is_auto_stitched || primary_id.is_none() {
                primary_id = Some(block_id);
            }
        }

        self.active_block_id = primary_id;
        self.selection_mode = SelectionMode::Span;
        self.focus_text = Some(span.focus_text.clone());
        self.focus_rects = span.focus_rects.clone();
        Some(span)
    }

    /// Switch into `Span` mode from an inline text selection inside the Popover,
    /// or pass `None` / empty text to return to `Paragraph` mode.
    pub fn set_focus_span(&mut self, focus: Option<String>) -> bool {
        if self.selected_blocks.is_empty() {
            return false;
        }
        match focus.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(trimmed) => {
                self.selection_mode = SelectionMode::Span;
                self.focus_text = Some(trimmed);
                self.refresh_focus_rects_from_current_page();
            }
            None => {
                self.selection_mode = SelectionMode::Paragraph;
                self.focus_text = None;
                self.focus_rects.clear();
            }
        }
        true
    }

    /// Remove a specific stacked block by its `block_id`.
    pub fn remove_selected_block(&mut self, block_id: u64) -> bool {
        let Some(pos) = self
            .selected_blocks
            .iter()
            .position(|b| b.block_id == block_id)
        else {
            return false;
        };
        self.selected_blocks.remove(pos);

        if self.active_block_id == Some(block_id) {
            self.active_block_id = self
                .selected_blocks
                .iter()
                .rev()
                .find(|b| b.on_current_page)
                .or_else(|| self.selected_blocks.last())
                .map(|b| b.block_id);
        }

        if self.selected_blocks.is_empty() {
            self.selection_mode = SelectionMode::Paragraph;
            self.focus_text = None;
            self.focus_rects.clear();
        } else if self.selection_mode == SelectionMode::Span {
            self.refresh_focus_rects_from_current_page();
        }
        true
    }

    /// Clear stacked blocks and keep only the latest block (preferring the latest block on the current page).
    pub fn clear_stacked_blocks(&mut self) -> bool {
        if self.selected_blocks.is_empty() {
            return false;
        }
        if self.selected_blocks.len() > 1 {
            let keep_idx = self
                .selected_blocks
                .iter()
                .rposition(|b| b.on_current_page)
                .unwrap_or(self.selected_blocks.len() - 1);
            let kept = self.selected_blocks.swap_remove(keep_idx);
            self.selected_blocks.clear();
            self.active_block_id = Some(kept.block_id);
            self.selected_blocks.push(kept);
        }
        if self.selection_mode == SelectionMode::Span {
            self.refresh_focus_rects_from_current_page();
        }
        true
    }

    /// Adjust the active current-page block's top/bottom line bounds (`delta_top`, `delta_bottom`).
    /// Negative `delta_top` expands upward; positive `delta_bottom` expands downward.
    pub fn adjust_active_range(
        &mut self,
        delta_top: i32,
        delta_bottom: i32,
    ) -> Option<(SelectedBlock, TargetWindowInfo)> {
        let target_idx = self
            .active_block_id
            .and_then(|id| {
                self.selected_blocks
                    .iter()
                    .position(|b| b.block_id == id && b.on_current_page)
            })
            .or_else(|| self.selected_blocks.iter().rposition(|b| b.on_current_page))?;

        let (column, line_range, col_line_count, hit_line_index) = {
            let blk = &self.selected_blocks[target_idx];
            (
                blk.column,
                blk.line_range,
                blk.column_line_count,
                blk.hit_line_index,
            )
        };
        let max_idx = col_line_count.saturating_sub(1);
        let new_start = (line_range.0 as i32 + delta_top).clamp(0, max_idx as i32) as usize;
        let new_end = (line_range.1 as i32 + delta_bottom).clamp(0, max_idx as i32) as usize;
        if new_start > new_end {
            return None;
        }

        let (updated_hit, window) = {
            let page = self.current_page.as_ref()?;
            let hit = page
                .page_index
                .build_hit_for_range(column, new_start, new_end, hit_line_index)?;
            (hit, page.window.clone())
        };

        let updated_block = {
            let blk = &mut self.selected_blocks[target_idx];
            blk.paragraph_text = updated_hit.paragraph_text;
            blk.paragraph_bbox = updated_hit.paragraph_bbox;
            blk.line_bboxes = updated_hit.line_bboxes;
            blk.line_range = updated_hit.line_range;
            blk.column_line_count = updated_hit.column_line_count;
            blk.hit_line_index = updated_hit.hit_line_index;
            self.active_block_id = Some(blk.block_id);
            blk.clone()
        };

        if self.selection_mode == SelectionMode::Span {
            self.refresh_focus_rects_from_current_page();
        }

        Some((updated_block, window))
    }

    fn refresh_focus_rects_from_current_page(&mut self) {
        let Some(needle) = self.focus_text.as_deref() else {
            self.focus_rects.clear();
            return;
        };
        let Some(page) = self.current_page.as_ref() else {
            self.focus_rects.clear();
            return;
        };
        let ranges: Vec<(ColumnSide, (usize, usize))> = self
            .selected_blocks
            .iter()
            .filter(|b| b.on_current_page)
            .map(|b| (b.column, b.line_range))
            .collect();
        self.focus_rects = page.page_index.find_focus_rects_in_blocks(&ranges, needle);
    }

    /// Synchronize `latest_selection` with the current multi-block & span selection state.
    pub fn sync_latest_selection(&mut self) -> Option<SelectionPayload> {
        let mut sel = self.latest_selection.clone()?;
        sel.id = self.next_seq();
        sel.selection_mode = self.selection_mode;
        sel.focus_text = self.focus_text.clone();
        sel.append_mode = self.append_mode;
        sel.auto_stitch_cross_column = self.auto_stitch_cross_column;
        sel.pinned = self.pinned;
        sel.recent_pages_count = self.recent_pages.len();

        if self.selected_blocks.is_empty() {
            sel.status = SelectionStatus::NoTextHit;
            sel.message = Some("已清空选段，按住 Alt + 左键可重新取段或划词。".into());
            sel.block_context.clear();
            sel.paragraph_text.clear();
            sel.blocks.clear();
            sel.line_range = (0, 0);
            sel.column_line_count = 0;
        } else {
            let block_context = self.composed_block_context();
            let active = self
                .active_current_page_block()
                .or_else(|| self.selected_blocks.last());
            sel.status = SelectionStatus::Matched;
            sel.message = None;
            sel.block_context = block_context.clone();
            sel.paragraph_text = block_context;
            sel.blocks = self.block_summaries();
            if let Some(blk) = active {
                sel.column = blk.column;
                sel.line_range = blk.line_range;
                sel.column_line_count = blk.column_line_count;
            }
        }

        self.latest_selection = Some(sel.clone());
        Some(sel)
    }

    pub fn clear_selection(&mut self) {
        self.selected_blocks.clear();
        self.active_block_id = None;
        self.selection_mode = SelectionMode::Paragraph;
        self.focus_text = None;
        self.focus_rects.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::OcrLine;

    fn dummy_window(hwnd: isize) -> TargetWindowInfo {
        let rc = Rect::new(0.0, 0.0, 1200.0, 700.0);
        TargetWindowInfo {
            hwnd,
            pid: 1234,
            title: "WeRead".into(),
            process_name: "WeRead.exe".into(),
            window_rect: rc,
            raw_window_rect: rc,
            monitor_work_area: rc,
            scale_factor: 1.0,
            possibly_elevated: false,
        }
    }

    fn make_line(text: &str, x1: f64, y1: f64, x2: f64, y2: f64) -> OcrLine {
        OcrLine {
            text: text.into(),
            bbox: Rect::new(x1, y1, x2, y2),
            score: 0.95,
            words: Vec::new(),
        }
    }

    fn make_cached_page(hwnd: isize, fp_val: u8, text: &str) -> CachedPage {
        let lines = vec![
            make_line(&format!("{text}第一段正文内容。"), 80.0, 100.0, 420.0, 124.0),
            make_line(&format!("{text}第二段正文内容。"), 80.0, 190.0, 420.0, 214.0),
        ];
        let cfg = ClusterConfig::default();
        CachedPage {
            hwnd,
            fingerprint: FrameFingerprint {
                grid: vec![fp_val; 64 * 64],
            },
            window: dummy_window(hwnd),
            page_index: PageIndex::build(&lines, 1000, 700, &cfg),
            ocr_engine: "Windows.Media.Ocr".into(),
            capture_method: CaptureMethod::WindowsGraphicsCapture,
        }
    }

    fn make_dual_page(hwnd: isize, fp_val: u8) -> CachedPage {
        let lines = vec![
            make_line("左栏第一段第一行正文内容很长", 128.0, 100.0, 520.0, 124.0),
            make_line("左栏第一段第二行结束。", 80.0, 134.0, 380.0, 158.0),
            make_line("左栏第二段第一行首行缩进开始", 128.0, 190.0, 520.0, 214.0),
            make_line("左栏第二段第二行结束。", 80.0, 224.0, 380.0, 248.0),
            make_line("右栏第一段第一行首行缩进开始", 708.0, 100.0, 1100.0, 124.0),
            make_line("右栏第一段第二行结束。", 660.0, 134.0, 960.0, 158.0),
            make_line("右栏第二段第一行首行缩进开始", 708.0, 190.0, 1100.0, 214.0),
            make_line("右栏第二段第二行结束。", 660.0, 224.0, 960.0, 248.0),
        ];
        let cfg = ClusterConfig::default();
        CachedPage {
            hwnd,
            fingerprint: FrameFingerprint {
                grid: vec![fp_val; 64 * 64],
            },
            window: dummy_window(hwnd),
            page_index: PageIndex::build(&lines, 1200, 700, &cfg),
            ocr_engine: "Windows.Media.Ocr".into(),
            capture_method: CaptureMethod::WindowsGraphicsCapture,
        }
    }

    #[test]
    fn context_store_caches_same_page_archives_recent_pages_and_adjusts_lines() {
        let mut store = ContextStore::default();
        store.set_current_page(make_cached_page(42, 100, "第一页"));

        // Same HWND + nearly identical fingerprint -> cache hit
        assert!(store.is_same_cached_page(
            42,
            &FrameFingerprint {
                grid: vec![101; 64 * 64]
            }
        ));
        // Different HWND -> cache miss
        assert!(!store.is_same_cached_page(
            99,
            &FrameFingerprint {
                grid: vec![100; 64 * 64]
            }
        ));

        // Hit line 0 and expand downward by 1 line
        let hit = store.hit_current_page(150.0, 112.0).expect("hit line 0");
        assert_eq!(hit.line_range, (0, 0));
        let (expanded, _) = store.adjust_active_range(0, 1).expect("expand bottom");
        assert_eq!(expanded.line_range, (0, 1));
        assert!(expanded.paragraph_text.contains("第二段"));

        // Turning pages archives previous page contexts up to MAX_RECENT_PAGES (3)
        store.set_current_page(make_cached_page(42, 140, "第二页"));
        store.set_current_page(make_cached_page(42, 180, "第三页"));
        store.set_current_page(make_cached_page(42, 220, "第四页"));
        store.set_current_page(make_cached_page(42, 240, "第五页"));

        assert_eq!(store.recent_pages_count(), MAX_RECENT_PAGES);
        let recent = store.recent_pages();
        assert!(!recent[0].contains("第一页"));
        assert!(recent[0].contains("第二页"));
        assert!(recent[2].contains("第四页"));
    }

    #[test]
    fn multi_block_stacking_deduplicates_deletes_and_handles_cross_page_overlay_filtering() {
        let mut store = ContextStore::default();
        store.set_current_page(make_dual_page(42, 10));

        // 1. Select left p1, then append right p1 (same page dual-column stacking)
        let b1 = store.select_at_point(240.0, 112.0, false).expect("left p1");
        assert_eq!(b1.len(), 1);
        let b2 = store.select_at_point(800.0, 112.0, true).expect("right p1");
        assert_eq!(b2.len(), 2);
        assert!(store.composed_block_context().contains("左栏第一段"));
        assert!(store.composed_block_context().contains("右栏第一段"));
        assert!(store.composed_block_context().contains("\n\n"));

        // 2. Clicking an already-selected block in append mode deduplicates & smoothly focuses it
        let b2_dup = store.select_at_point(240.0, 112.0, true).expect("dedup left p1");
        assert_eq!(b2_dup.len(), 2);
        assert_eq!(store.active_current_page_block().unwrap().column, ColumnSide::Left);

        // 3. Remove the first block by ID
        let first_id = store.selected_blocks()[0].block_id;
        assert!(store.remove_selected_block(first_id));
        assert_eq!(store.selected_blocks().len(), 1);
        assert_eq!(store.selected_blocks()[0].column, ColumnSide::Right);

        // 4. Turn page and append a block from page 2 -> page 1 block kept in text, excluded from current-page overlay
        store.set_current_page(make_cached_page(42, 180, "下一页"));
        assert_eq!(store.current_page_blocks().len(), 0);
        let stacked_cross_page = store.select_at_point(150.0, 112.0, true).expect("page 2 p1");
        assert_eq!(stacked_cross_page.len(), 2);
        assert!(!stacked_cross_page[0].on_current_page);
        assert!(stacked_cross_page[1].on_current_page);
        assert_eq!(store.current_page_blocks().len(), 1);
        let merged = store.composed_block_context();
        assert!(merged.contains("右栏第一段"));
        assert!(merged.contains("下一页第一段"));

        // 5. Clear stacked blocks keeps only the latest current-page block
        assert!(store.clear_stacked_blocks());
        assert_eq!(store.selected_blocks().len(), 1);
        assert!(store.selected_blocks()[0].on_current_page);
        assert!(store.composed_block_context().contains("下一页第一段"));
    }

    #[test]
    fn inline_set_focus_span_switches_modes_and_resolves_overlay_focus_rects() {
        let mut store = ContextStore::default();
        store.set_current_page(make_cached_page(42, 50, "示例"));
        store.select_at_point(150.0, 112.0, false).expect("hit");
        assert_eq!(store.selection_mode(), SelectionMode::Paragraph);

        assert!(store.set_focus_span(Some("第一段正文".into())));
        assert_eq!(store.selection_mode(), SelectionMode::Span);
        assert_eq!(store.focus_text(), Some("第一段正文"));
        assert_eq!(store.focus_rects().len(), 1);

        // Reset back to full paragraph mode
        assert!(store.set_focus_span(None));
        assert_eq!(store.selection_mode(), SelectionMode::Paragraph);
        assert!(store.focus_text().is_none());
        assert!(store.focus_rects().is_empty());
    }
}
