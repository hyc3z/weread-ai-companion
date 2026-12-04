export interface Rect {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export type ColumnSide = "single" | "left" | "right";
export type SelectionStatus = "loading" | "matched" | "no_text_hit" | "error";
export type WindowFilterMode = "all_windows" | "reader_whitelist";

export interface SelectionPayload {
  id: number;
  status: SelectionStatus;
  message: string | null;
  paragraph_text: string;
  page_context_preview: string;
  page_context_chars: number;
  recent_pages_count: number;
  column: ColumnSide;
  is_dual_column: boolean;
  line_range: [number, number];
  column_line_count: number;
  window_title: string;
  process_name: string;
  ocr_engine: string;
  capture_method: string;
  cache_hit: boolean;
  capture_ms: number;
  ocr_ms: number;
  pinned: boolean;
  possibly_elevated: boolean;
}

export interface OverlayPayload {
  visible: boolean;
  padding_css: number;
  line_rects_css: Rect[];
  outer_rect_css: Rect;
}

export interface CompanionStatus {
  app_version: string;
  hook_enabled: boolean;
  filter_mode: WindowFilterMode;
  ocr_engine: string;
  recent_pages_count: number;
  pinned: boolean;
}
