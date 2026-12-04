export interface Rect {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export type ColumnSide = "single" | "left" | "right";
export type SelectionStatus = "loading" | "matched" | "no_text_hit" | "error";
export type SelectionMode = "paragraph" | "span";
export type WindowFilterMode = "all_windows" | "reader_whitelist";

export interface SelectedBlockSummary {
  block_id: number;
  column: ColumnSide;
  line_range: [number, number];
  column_line_count: number;
  preview: string;
  char_count: number;
  on_current_page: boolean;
  is_auto_stitched: boolean;
}

export interface SelectionPayload {
  id: number;
  status: SelectionStatus;
  message: string | null;
  selection_mode: SelectionMode;
  focus_text: string | null;
  block_context: string;
  paragraph_text: string;
  blocks: SelectedBlockSummary[];
  page_context_preview: string;
  page_context_chars: number;
  recent_pages_count: number;
  column: ColumnSide;
  is_dual_column: boolean;
  line_range: [number, number];
  column_line_count: number;
  append_mode: boolean;
  auto_stitch_cross_column: boolean;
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

export interface OverlayBlock {
  block_id: number;
  column: ColumnSide;
  is_auto_stitched: boolean;
  outer_rect_css: Rect;
  line_rects_css: Rect[];
}

export interface OverlayPayload {
  visible: boolean;
  mode: SelectionMode;
  padding_css: number;
  blocks: OverlayBlock[];
  focus_rects_css: Rect[];
  drag_preview_rect_css: Rect | null;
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
  append_mode: boolean;
  auto_stitch_cross_column: boolean;
}
