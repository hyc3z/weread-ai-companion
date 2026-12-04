use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::capture::{CaptureMethod, FrameFingerprint, TargetWindowInfo};
use crate::ocr::Rect;
use crate::paragraph_cluster::{ClusterConfig, ColumnSide, PageIndex, ParagraphHit};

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

/// Payload pushed to the Popover frontend whenever a paragraph is hit or adjusted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectionPayload {
    pub id: u64,
    pub status: SelectionStatus,
    pub message: Option<String>,
    pub paragraph_text: String,
    pub page_context_preview: String,
    pub page_context_chars: usize,
    pub recent_pages_count: usize,
    pub column: ColumnSide,
    pub is_dual_column: bool,
    pub line_range: (usize, usize),
    pub column_line_count: usize,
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

/// Payload pushed to the transparent click-through Overlay window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlayPayload {
    pub visible: bool,
    /// Outer padding in CSS pixels around the merged paragraph bounding box.
    pub padding_css: f64,
    /// Per-line highlight boxes relative to the Overlay window top-left (in CSS pixels).
    pub line_rects_css: Vec<Rect>,
    /// Merged paragraph bounding box relative to the Overlay window top-left (in CSS pixels).
    pub outer_rect_css: Rect,
}

/// Holds the active page index, same-page cache, active selection, and sliding recent-page buffer.
pub struct ContextStore {
    current_page: Option<CachedPage>,
    active_hit: Option<ParagraphHit>,
    recent_pages: VecDeque<String>,
    latest_selection: Option<SelectionPayload>,
    latest_overlay: Option<OverlayPayload>,
    pinned: bool,
    seq: u64,
    pub cluster_config: ClusterConfig,
}

impl Default for ContextStore {
    fn default() -> Self {
        Self {
            current_page: None,
            active_hit: None,
            recent_pages: VecDeque::with_capacity(MAX_RECENT_PAGES + 1),
            latest_selection: None,
            latest_overlay: None,
            pinned: false,
            seq: 0,
            cluster_config: ClusterConfig::default(),
        }
    }
}

impl ContextStore {
    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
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

    /// Store a newly OCR'd page, archiving the previous page's full text into `recent_pages`.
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
        self.current_page = Some(page);
    }

    /// Resolve a window-relative click point against the currently cached page.
    pub fn hit_current_page(&mut self, rx: f64, ry: f64) -> Option<ParagraphHit> {
        let hit = self
            .current_page
            .as_ref()?
            .page_index
            .hit_paragraph(rx, ry, &self.cluster_config)?;
        self.active_hit = Some(hit.clone());
        Some(hit)
    }

    /// Adjust the active paragraph's top/bottom line bounds (`delta_top`, `delta_bottom`).
    /// Negative `delta_top` expands upward; positive `delta_bottom` expands downward.
    pub fn adjust_active_range(
        &mut self,
        delta_top: i32,
        delta_bottom: i32,
    ) -> Option<(ParagraphHit, TargetWindowInfo)> {
        let page = self.current_page.as_ref()?;
        let active = self.active_hit.as_ref()?;
        let max_idx = active.column_line_count.saturating_sub(1);

        let new_start = (active.line_range.0 as i32 + delta_top).clamp(0, max_idx as i32) as usize;
        let new_end = (active.line_range.1 as i32 + delta_bottom).clamp(0, max_idx as i32) as usize;
        if new_start > new_end {
            return None;
        }

        let updated = page.page_index.build_hit_for_range(
            active.column,
            new_start,
            new_end,
            active.hit_line_index,
        )?;
        self.active_hit = Some(updated.clone());
        Some((updated, page.window.clone()))
    }

    pub fn set_active_hit(&mut self, hit: Option<ParagraphHit>) {
        self.active_hit = hit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::OcrLine;

    fn dummy_window(hwnd: isize) -> TargetWindowInfo {
        let rc = Rect::new(0.0, 0.0, 1000.0, 700.0);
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

    fn make_cached_page(hwnd: isize, fp_val: u8, text: &str) -> CachedPage {
        let lines = vec![
            OcrLine {
                text: format!("{text}第一段正文内容。"),
                bbox: Rect::new(80.0, 100.0, 420.0, 124.0),
                score: 0.95,
            },
            OcrLine {
                text: format!("{text}第二段正文内容。"),
                bbox: Rect::new(80.0, 190.0, 420.0, 214.0),
                score: 0.95,
            },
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
}
