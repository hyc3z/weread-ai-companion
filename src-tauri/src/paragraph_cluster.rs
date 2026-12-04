use serde::{Deserialize, Serialize};

use crate::ocr::{join_ocr_tokens, synthesize_char_words, OcrLine, OcrWord, Rect};

/// Column classification for a clustered page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnSide {
    Single,
    Left,
    Right,
}

/// Detected layout geometry for a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnLayout {
    pub is_dual_column: bool,
    pub split_x: Option<f64>,
    pub left_lines: Vec<OcrLine>,
    pub right_lines: Vec<OcrLine>,
}

/// Reason why bidirectional paragraph expansion stopped at a line boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryReason {
    LineGapJump,
    FontSizeChange,
    FirstLineIndent,
    ShortTerminalLine,
}

/// Typography statistics for a single text column.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColumnStats {
    pub median_height: f64,
    pub typical_gap: f64,
    pub col_left: f64,
    pub col_right: f64,
    pub char_width: f64,
}

/// Tunable thresholds for noise filtering, dual-column splitting, and paragraph expansion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterConfig {
    pub min_score: f32,
    /// Horizontal window `[gutter_min_ratio, gutter_max_ratio]` where dual-column split is searched.
    pub gutter_min_ratio: f64,
    pub gutter_max_ratio: f64,
    /// Minimum blank gutter width as a fraction of image width.
    pub min_gutter_width_ratio: f64,
    /// Vertical overlap ratio threshold for merging fragments on the same logical line.
    pub same_line_overlap_ratio: f64,
    /// Maximum horizontal gap between same-line fragments in multiples of line height.
    pub same_line_max_gap_mult: f64,
    /// Maximum height ratio `max(h1, h2) / min(h1, h2)` allowed when merging same-line fragments.
    pub same_line_max_height_ratio: f64,
    /// Maximum vertical distance (in multiples of median line height) when clicking inter-line gap.
    pub hit_vertical_tolerance_mult: f64,
    /// Gap jump multipliers: `gap > max(gap_jump_mult * G, gap_height_mult * H)`.
    pub gap_jump_mult: f64,
    pub gap_height_mult: f64,
    /// Relative line-height jump threshold for heading vs body split.
    pub font_size_jump_mult: f64,
    /// First-line indent threshold in multiples of `char_w`.
    pub first_line_indent_mult: f64,
    /// Short terminal line right-margin threshold in multiples of `char_w`.
    pub short_line_right_margin_mult: f64,
    /// Filter tiny bottom-right floating action buttons (`AI`, `听`, etc.).
    pub filter_floating_buttons: bool,
    /// Filter layout-separated window chrome (narrow edge UI toolbars and sparse top chrome).
    pub filter_window_chrome: bool,
}

impl Default for ClusterConfig {
    fn default() -> Self {
        Self {
            min_score: 0.35,
            gutter_min_ratio: 0.35,
            gutter_max_ratio: 0.65,
            min_gutter_width_ratio: 0.03,
            same_line_overlap_ratio: 0.60,
            same_line_max_gap_mult: 2.50,
            same_line_max_height_ratio: 1.50,
            hit_vertical_tolerance_mult: 1.20,
            gap_jump_mult: 1.55,
            gap_height_mult: 0.55,
            font_size_jump_mult: 0.35,
            first_line_indent_mult: 1.30,
            short_line_right_margin_mult: 2.20,
            filter_floating_buttons: true,
            filter_window_chrome: true,
        }
    }
}

/// Indexed page representation cached per frame so repeated clicks on the same page
/// avoid re-running OCR and allow instant line-boundary adjustments.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageIndex {
    pub image_width: u32,
    pub image_height: u32,
    pub is_dual_column: bool,
    pub split_x: Option<f64>,
    pub left_lines: Vec<OcrLine>,
    pub right_lines: Vec<OcrLine>,
    pub left_stats: Option<ColumnStats>,
    pub right_stats: Option<ColumnStats>,
    pub page_context: String,
}

/// Result of resolving a click point to a natural paragraph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParagraphHit {
    pub column: ColumnSide,
    pub paragraph_text: String,
    /// Merged outer bounding box in image-relative physical pixels.
    pub paragraph_bbox: Rect,
    /// Per-line bounding boxes for crisp visual highlighting.
    pub line_bboxes: Vec<Rect>,
    /// Inclusive `(start_idx, end_idx)` within the hit column's logical lines.
    pub line_range: (usize, usize),
    /// Total logical lines in the hit column (for UI expand/shrink affordances).
    pub column_line_count: usize,
    /// The specific logical line index originally hit by the click.
    pub hit_line_index: usize,
}

/// Result of resolving a reading-flow drag selection (`Alt + Drag`) to a word/sentence span
/// together with its automatically extracted surrounding paragraph block(s).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpanHit {
    pub focus_text: String,
    /// Per-line merged highlight rectangles for the selected words (image-relative physical pixels).
    pub focus_rects: Vec<Rect>,
    /// Merged outer bounding box of `focus_rects`.
    pub focus_bbox: Rect,
    /// Surrounding full natural paragraph block(s) serving as `block_context`:
    /// `(paragraph_hit, is_auto_stitched)`.
    pub blocks: Vec<(ParagraphHit, bool)>,
}

/// Join multiple stacked or stitched paragraph blocks into a single coherent text string:
/// - If the accumulated text does NOT end with sentence-terminating punctuation, seamlessly stitch
///   via `join_ocr_tokens` (handles cross-column and cross-page mid-sentence continuations).
/// - Otherwise separate independent paragraphs with `\n\n`.
pub fn compose_blocks_text<S: AsRef<str>>(blocks: &[S]) -> String {
    let mut out = String::new();
    for raw in blocks {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty() {
            continue;
        }
        if out.is_empty() {
            out.push_str(trimmed);
        } else if !ends_with_sentence_terminal(&out) {
            out = join_ocr_tokens(&[out.as_str(), trimmed]);
        } else {
            out.push_str("\n\n");
            out.push_str(trimmed);
        }
    }
    out
}

impl PageIndex {
    /// Build a clustered page index from raw OCR lines.
    pub fn build(
        raw_lines: &[OcrLine],
        image_width: u32,
        image_height: u32,
        config: &ClusterConfig,
    ) -> Self {
        let filtered = filter_noise_lines(raw_lines, image_width, image_height, config);
        let layout = detect_columns(&filtered, image_width, image_height, config);

        let left_lines = merge_same_line_fragments(&layout.left_lines, config);
        let right_lines = merge_same_line_fragments(&layout.right_lines, config);

        let left_stats = compute_column_stats(&left_lines);
        let right_stats = compute_column_stats(&right_lines);

        let cross_col_stitch = layout.is_dual_column
            && check_cross_column_continuation(
                &left_lines,
                left_stats.as_ref(),
                &right_lines,
                right_stats.as_ref(),
                config,
            );

        let page_context = build_page_context(
            &left_lines,
            left_stats.as_ref(),
            &right_lines,
            right_stats.as_ref(),
            config,
            cross_col_stitch,
        );

        Self {
            image_width,
            image_height,
            is_dual_column: layout.is_dual_column,
            split_x: layout.split_x,
            left_lines,
            right_lines,
            left_stats,
            right_stats,
            page_context,
        }
    }

    /// True when this dual-column page's left-column last line continues mid-sentence into
    /// the right-column first line (no terminal punctuation on left last line, no first-line
    /// indent on right first line, and consistent body font size).
    pub fn can_stitch_cross_column(&self, config: &ClusterConfig) -> bool {
        self.is_dual_column
            && check_cross_column_continuation(
                &self.left_lines,
                self.left_stats.as_ref(),
                &self.right_lines,
                self.right_stats.as_ref(),
                config,
            )
    }

    /// Resolve a window/image-relative click point `(rx, ry)` to a complete natural paragraph.
    pub fn hit_paragraph(
        &self,
        rx: f64,
        ry: f64,
        config: &ClusterConfig,
    ) -> Option<ParagraphHit> {
        let (column, lines, stats) = if self.is_dual_column {
            let split_x = self.split_x.unwrap_or(self.image_width as f64 * 0.5);
            if rx < split_x {
                (ColumnSide::Left, &self.left_lines, self.left_stats.as_ref()?)
            } else {
                (
                    ColumnSide::Right,
                    &self.right_lines,
                    self.right_stats.as_ref()?,
                )
            }
        } else {
            (
                ColumnSide::Single,
                &self.left_lines,
                self.left_stats.as_ref()?,
            )
        };

        let hit_idx = find_hit_line(lines, stats, rx, ry, config)?;
        let (start, end) = expand_paragraph_range(lines, stats, hit_idx, config);
        self.build_hit_for_range(column, start, end, hit_idx)
    }

    /// Resolve a click point `(rx, ry)` to one or two paragraph blocks, automatically stitching
    /// a broken cross-column sentence symmetrically when `auto_stitch` is enabled.
    /// Returned entries are in reading order as `(ParagraphHit, is_auto_stitched)`.
    pub fn hit_paragraph_blocks(
        &self,
        rx: f64,
        ry: f64,
        config: &ClusterConfig,
        auto_stitch: bool,
    ) -> Option<Vec<(ParagraphHit, bool)>> {
        let primary = self.hit_paragraph(rx, ry, config)?;
        if !auto_stitch || !self.can_stitch_cross_column(config) {
            return Some(vec![(primary, false)]);
        }

        // Case 1: Clicked left column's last paragraph -> append right column's first paragraph.
        if primary.column == ColumnSide::Left
            && primary.line_range.1 + 1 == self.left_lines.len()
        {
            if let Some(right_stats) = self.right_stats.as_ref() {
                let (r_start, r_end) =
                    expand_paragraph_range(&self.right_lines, right_stats, 0, config);
                if let Some(right_hit) =
                    self.build_hit_for_range(ColumnSide::Right, r_start, r_end, 0)
                {
                    return Some(vec![(primary, false), (right_hit, true)]);
                }
            }
        }

        // Case 2 (Symmetric): Clicked right column's first paragraph -> prepend left column's last paragraph.
        if primary.column == ColumnSide::Right && primary.line_range.0 == 0 {
            if let Some(left_stats) = self.left_stats.as_ref() {
                let last_idx = self.left_lines.len().saturating_sub(1);
                let (l_start, l_end) =
                    expand_paragraph_range(&self.left_lines, left_stats, last_idx, config);
                if let Some(left_hit) =
                    self.build_hit_for_range(ColumnSide::Left, l_start, l_end, last_idx)
                {
                    return Some(vec![(left_hit, true), (primary, false)]);
                }
            }
        }

        Some(vec![(primary, false)])
    }

    /// Resolve a reading-flow drag selection between `(start_x, start_y)` and `(end_x, end_y)`
    /// into the exact selected word/sentence span plus the complete surrounding paragraph block(s).
    pub fn hit_span(
        &self,
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        config: &ClusterConfig,
        auto_stitch: bool,
    ) -> Option<SpanHit> {
        // Flatten page lines into reading order: (ColumnSide, col_line_idx, &OcrLine).
        let mut reading_lines: Vec<(ColumnSide, usize, &OcrLine)> =
            Vec::with_capacity(self.left_lines.len() + self.right_lines.len());
        let left_col = if self.is_dual_column {
            ColumnSide::Left
        } else {
            ColumnSide::Single
        };
        for (i, l) in self.left_lines.iter().enumerate() {
            reading_lines.push((left_col, i, l));
        }
        let left_len = self.left_lines.len();
        if self.is_dual_column {
            for (i, l) in self.right_lines.iter().enumerate() {
                reading_lines.push((ColumnSide::Right, i, l));
            }
        }
        if reading_lines.is_empty() {
            return None;
        }

        let resolve_endpoint = |px: f64, py: f64, forgiving: bool| -> Option<usize> {
            let (col_offset, lines, stats) = if self.is_dual_column {
                let split_x = self.split_x.unwrap_or(self.image_width as f64 * 0.5);
                if px < split_x {
                    (0usize, &self.left_lines, self.left_stats.as_ref()?)
                } else {
                    (left_len, &self.right_lines, self.right_stats.as_ref()?)
                }
            } else {
                (0usize, &self.left_lines, self.left_stats.as_ref()?)
            };
            let idx = find_hit_line(lines, stats, px, py, config).or_else(|| {
                if forgiving {
                    find_nearest_line_for_drag(lines, stats, py)
                } else {
                    None
                }
            })?;
            Some(col_offset + idx)
        };

        let mut idx_a = resolve_endpoint(start_x, start_y, false);
        let mut idx_b = resolve_endpoint(end_x, end_y, false);

        // If one endpoint landed slightly outside text bounds while the other hit (or drag box
        // intersects text), use forgiving vertical snap so dragging slightly past line edges works.
        if idx_a.is_none() || idx_b.is_none() {
            let drag_rect = Rect::new(
                start_x.min(end_x),
                start_y.min(end_y),
                start_x.max(end_x),
                start_y.max(end_y),
            );
            let touches_any_line = idx_a.is_some()
                || idx_b.is_some()
                || reading_lines.iter().any(|(_, _, l)| {
                    drag_rect.x2 >= l.bbox.x1
                        && drag_rect.x1 <= l.bbox.x2
                        && drag_rect.y2 >= l.bbox.y1
                        && drag_rect.y1 <= l.bbox.y2
                });
            if !touches_any_line {
                return None;
            }
            if idx_a.is_none() {
                idx_a = resolve_endpoint(start_x, start_y, true);
            }
            if idx_b.is_none() {
                idx_b = resolve_endpoint(end_x, end_y, true);
            }
        }

        let (idx_a, idx_b) = (idx_a?, idx_b?);

        let (from_idx, from_x, to_idx, to_x) = if idx_a < idx_b {
            (idx_a, start_x, idx_b, end_x)
        } else if idx_a > idx_b {
            (idx_b, end_x, idx_a, start_x)
        } else {
            (idx_a, start_x.min(end_x), idx_b, start_x.max(end_x))
        };

        let can_stitch = self.can_stitch_cross_column(config);
        let mut selected_segments: Vec<(ColumnSide, usize, String, Rect)> = Vec::new();

        for r_idx in from_idx..=to_idx {
            let (col, col_line_idx, line) = reading_lines[r_idx];
            let words = line.effective_words();
            if words.is_empty() {
                continue;
            }

            let picked: Vec<&OcrWord> = if from_idx == to_idx {
                select_words_in_x_range(&words, from_x, to_x)
            } else if r_idx == from_idx {
                select_words_from_x(&words, from_x)
            } else if r_idx == to_idx {
                select_words_to_x(&words, to_x)
            } else {
                words.iter().collect()
            };

            if picked.is_empty() {
                continue;
            }

            let word_texts: Vec<&str> = picked.iter().map(|w| w.text.as_str()).collect();
            let seg_text = join_ocr_tokens(&word_texts);
            if seg_text.trim().is_empty() {
                continue;
            }
            let seg_rect = picked
                .iter()
                .skip(1)
                .fold(picked[0].bbox, |acc, w| acc.union(&w.bbox));
            selected_segments.push((col, col_line_idx, seg_text, seg_rect));
        }

        if selected_segments.is_empty() {
            return None;
        }

        // Compose `focus_text`, inserting `\n\n` only when crossing a genuine paragraph boundary
        // (and joining seamlessly within a paragraph or across a cross-column continuation).
        let mut focus_text = String::new();
        let mut focus_rects: Vec<Rect> = Vec::with_capacity(selected_segments.len());
        let mut prev_meta: Option<(ColumnSide, usize)> = None;

        for (col, col_line_idx, seg_text, seg_rect) in &selected_segments {
            if focus_text.is_empty() {
                focus_text.push_str(seg_text);
            } else {
                let is_para_break = match prev_meta {
                    Some((prev_col, prev_idx)) if prev_col == *col => {
                        let (lines, stats_opt) = match col {
                            ColumnSide::Single | ColumnSide::Left => {
                                (&self.left_lines, self.left_stats.as_ref())
                            }
                            ColumnSide::Right => (&self.right_lines, self.right_stats.as_ref()),
                        };
                        if let Some(stats) = stats_opt {
                            (prev_idx..*col_line_idx).any(|k| {
                                k + 1 < lines.len()
                                    && detect_paragraph_boundary(
                                        &lines[k],
                                        &lines[k + 1],
                                        stats,
                                        config,
                                    )
                                    .is_some()
                            })
                        } else {
                            false
                        }
                    }
                    Some((ColumnSide::Left, prev_idx)) if *col == ColumnSide::Right => {
                        let left_has_break = self.left_stats.as_ref().map_or(false, |stats| {
                            (prev_idx..self.left_lines.len().saturating_sub(1)).any(|k| {
                                detect_paragraph_boundary(
                                    &self.left_lines[k],
                                    &self.left_lines[k + 1],
                                    stats,
                                    config,
                                )
                                .is_some()
                            })
                        });
                        let right_has_break = self.right_stats.as_ref().map_or(false, |stats| {
                            (0..*col_line_idx).any(|k| {
                                k + 1 < self.right_lines.len()
                                    && detect_paragraph_boundary(
                                        &self.right_lines[k],
                                        &self.right_lines[k + 1],
                                        stats,
                                        config,
                                    )
                                    .is_some()
                            })
                        });
                        left_has_break
                            || right_has_break
                            || (!can_stitch && ends_with_sentence_terminal(&focus_text))
                    }
                    _ => ends_with_sentence_terminal(&focus_text),
                };

                if is_para_break {
                    focus_text.push_str("\n\n");
                    focus_text.push_str(seg_text);
                } else {
                    focus_text = join_ocr_tokens(&[focus_text.as_str(), seg_text.as_str()]);
                }
            }
            focus_rects.push(*seg_rect);
            prev_meta = Some((*col, *col_line_idx));
        }

        let focus_bbox = focus_rects
            .iter()
            .skip(1)
            .fold(focus_rects[0], |acc, r| acc.union(r));

        // Collect all unique full natural paragraphs touched by the selected lines.
        let mut block_specs: Vec<(ColumnSide, usize, usize, usize, bool)> = Vec::new();
        for (col, col_line_idx, _, _) in &selected_segments {
            let (lines, stats_opt) = match col {
                ColumnSide::Single | ColumnSide::Left => {
                    (&self.left_lines, self.left_stats.as_ref())
                }
                ColumnSide::Right => (&self.right_lines, self.right_stats.as_ref()),
            };
            let Some(stats) = stats_opt else {
                continue;
            };
            let (p_start, p_end) = expand_paragraph_range(lines, stats, *col_line_idx, config);
            if !block_specs
                .iter()
                .any(|&(c, s, e, _, _)| c == *col && s == p_start && e == p_end)
            {
                block_specs.push((*col, p_start, p_end, *col_line_idx, false));
            }
        }

        // If cross-column auto-stitch is enabled and the span touches one side of a broken
        // cross-column sentence, include the paired side as complete `block_context`.
        if auto_stitch && can_stitch {
            let has_left_last = block_specs
                .iter()
                .any(|&(c, _, e, _, _)| c == ColumnSide::Left && e + 1 == self.left_lines.len());
            let has_right_first = block_specs
                .iter()
                .any(|&(c, s, _, _, _)| c == ColumnSide::Right && s == 0);

            if has_left_last && !has_right_first {
                if let Some(right_stats) = self.right_stats.as_ref() {
                    let (r_start, r_end) =
                        expand_paragraph_range(&self.right_lines, right_stats, 0, config);
                    block_specs.push((ColumnSide::Right, r_start, r_end, 0, true));
                }
            } else if has_right_first && !has_left_last {
                if let Some(left_stats) = self.left_stats.as_ref() {
                    let last_idx = self.left_lines.len().saturating_sub(1);
                    let (l_start, l_end) =
                        expand_paragraph_range(&self.left_lines, left_stats, last_idx, config);
                    block_specs.insert(0, (ColumnSide::Left, l_start, l_end, last_idx, true));
                }
            }
        }

        let mut blocks: Vec<(ParagraphHit, bool)> = Vec::with_capacity(block_specs.len());
        for (col, p_start, p_end, hit_line_idx, is_stitched) in block_specs {
            if let Some(hit) = self.build_hit_for_range(col, p_start, p_end, hit_line_idx) {
                blocks.push((hit, is_stitched));
            }
        }
        if blocks.is_empty() {
            return None;
        }

        Some(SpanHit {
            focus_text,
            focus_rects,
            focus_bbox,
            blocks,
        })
    }

    /// Best-effort lookup of word highlight rectangles on this page matching `needle`
    /// inside the given `(column, line_range)` block slices. Used when a user highlights
    /// a sub-span inside the Popover card to mirror dual-layer highlighting on the Overlay.
    pub fn find_focus_rects_in_blocks(
        &self,
        block_ranges: &[(ColumnSide, (usize, usize))],
        needle: &str,
    ) -> Vec<Rect> {
        let needle_clean: String = needle.chars().filter(|c| !c.is_whitespace()).collect();
        if needle_clean.is_empty() {
            return Vec::new();
        }

        // Flatten words across current-page blocks with a parallel whitespace-free char map.
        struct WordEntry {
            line_key: (u8, usize),
            bbox: Rect,
            char_start: usize,
            char_end: usize,
        }

        let mut flat = String::new();
        let mut entries: Vec<WordEntry> = Vec::new();
        let mut char_cursor = 0usize;

        for &(col, (start, end)) in block_ranges {
            let lines = match col {
                ColumnSide::Single | ColumnSide::Left => &self.left_lines,
                ColumnSide::Right => &self.right_lines,
            };
            let col_tag: u8 = match col {
                ColumnSide::Single => 0,
                ColumnSide::Left => 1,
                ColumnSide::Right => 2,
            };
            if lines.is_empty() || start > end || end >= lines.len() {
                continue;
            }
            for (offset, line) in lines[start..=end].iter().enumerate() {
                let line_idx = start + offset;
                for word in line.effective_words() {
                    let w_clean: String =
                        word.text.chars().filter(|c| !c.is_whitespace()).collect();
                    let len = w_clean.chars().count();
                    if len == 0 {
                        continue;
                    }
                    flat.push_str(&w_clean);
                    entries.push(WordEntry {
                        line_key: (col_tag, line_idx),
                        bbox: word.bbox,
                        char_start: char_cursor,
                        char_end: char_cursor + len,
                    });
                    char_cursor += len;
                }
            }
        }

        let Some(byte_pos) = flat.find(&needle_clean) else {
            return Vec::new();
        };
        let match_start = flat[..byte_pos].chars().count();
        let match_end = match_start + needle_clean.chars().count();

        let mut per_line: Vec<((u8, usize), Rect)> = Vec::new();
        for entry in entries {
            if entry.char_end <= match_start || entry.char_start >= match_end {
                continue;
            }
            if let Some(last) = per_line.last_mut() {
                if last.0 == entry.line_key {
                    last.1 = last.1.union(&entry.bbox);
                    continue;
                }
            }
            per_line.push((entry.line_key, entry.bbox));
        }

        per_line.into_iter().map(|(_, r)| r).collect()
    }

    /// Build a `ParagraphHit` from an explicit inclusive line range (used for `↑ 扩一行 / ↓ 扩一行`).
    pub fn build_hit_for_range(
        &self,
        column: ColumnSide,
        start: usize,
        end: usize,
        hit_line_index: usize,
    ) -> Option<ParagraphHit> {
        let lines = match column {
            ColumnSide::Single | ColumnSide::Left => &self.left_lines,
            ColumnSide::Right => &self.right_lines,
        };
        if lines.is_empty() || start > end || end >= lines.len() {
            return None;
        }
        let slice = &lines[start..=end];
        let texts: Vec<&str> = slice.iter().map(|l| l.text.as_str()).collect();
        let paragraph_text = join_ocr_tokens(&texts);

        let mut paragraph_bbox = slice[0].bbox;
        let mut line_bboxes = Vec::with_capacity(slice.len());
        for line in slice {
            paragraph_bbox = paragraph_bbox.union(&line.bbox);
            line_bboxes.push(line.bbox);
        }

        Some(ParagraphHit {
            column,
            paragraph_text,
            paragraph_bbox,
            line_bboxes,
            line_range: (start, end),
            column_line_count: lines.len(),
            hit_line_index: hit_line_index.clamp(start, end),
        })
    }
}

fn check_cross_column_continuation(
    left_lines: &[OcrLine],
    left_stats: Option<&ColumnStats>,
    right_lines: &[OcrLine],
    right_stats: Option<&ColumnStats>,
    config: &ClusterConfig,
) -> bool {
    let (Some(left_last), Some(right_first)) = (left_lines.last(), right_lines.first()) else {
        return false;
    };
    let (Some(l_stats), Some(r_stats)) = (left_stats, right_stats) else {
        return false;
    };

    // Left column's last line must NOT terminate with sentence-ending punctuation.
    if ends_with_sentence_terminal(&left_last.text) {
        return false;
    }

    // Right column's first line must have NO first-line indentation.
    if (right_first.bbox.x1 - r_stats.col_left) >= config.first_line_indent_mult * r_stats.char_width
    {
        return false;
    }

    // Font sizes must be consistent with body text and with each other (not headings/captions).
    if (right_first.bbox.height() - r_stats.median_height).abs()
        > config.font_size_jump_mult * r_stats.median_height
    {
        return false;
    }
    if (left_last.bbox.height() - l_stats.median_height).abs()
        > config.font_size_jump_mult * l_stats.median_height
    {
        return false;
    }
    let ref_h = l_stats.median_height.min(r_stats.median_height).max(1.0);
    if (left_last.bbox.height() - right_first.bbox.height()).abs()
        > config.font_size_jump_mult * ref_h
    {
        return false;
    }

    true
}

fn find_nearest_line_for_drag(lines: &[OcrLine], stats: &ColumnStats, py: f64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let max_vdist = 2.5 * stats.median_height;
    let mut nearest: Option<(usize, f64)> = None;
    for (i, line) in lines.iter().enumerate() {
        let vdist = if py < line.bbox.y1 {
            line.bbox.y1 - py
        } else if py > line.bbox.y2 {
            py - line.bbox.y2
        } else {
            0.0
        };
        if vdist <= max_vdist && nearest.map_or(true, |(_, best)| vdist < best) {
            nearest = Some((i, vdist));
        }
    }
    nearest.map(|(idx, _)| idx)
}

fn select_words_in_x_range(words: &[OcrWord], from_x: f64, to_x: f64) -> Vec<&OcrWord> {
    let mut picked: Vec<&OcrWord> = words
        .iter()
        .filter(|w| {
            let cx = w.bbox.center_x();
            let ww = w.bbox.width().max(1e-6);
            let overlap = (w.bbox.x2.min(to_x) - w.bbox.x1.max(from_x)).max(0.0);
            (cx >= from_x && cx <= to_x) || (overlap / ww >= 0.35)
        })
        .collect();

    if picked.is_empty() {
        // Fallback when a narrow drag falls strictly inside a single wide word.
        picked = words
            .iter()
            .filter(|w| w.bbox.x2 > from_x && w.bbox.x1 < to_x)
            .collect();
    }
    picked
}

fn select_words_from_x(words: &[OcrWord], from_x: f64) -> Vec<&OcrWord> {
    words
        .iter()
        .filter(|w| {
            let ww = w.bbox.width().max(1e-6);
            let overlap = (w.bbox.x2 - from_x).max(0.0);
            w.bbox.center_x() >= from_x || (overlap / ww >= 0.35)
        })
        .collect()
}

fn select_words_to_x(words: &[OcrWord], to_x: f64) -> Vec<&OcrWord> {
    words
        .iter()
        .filter(|w| {
            let ww = w.bbox.width().max(1e-6);
            let overlap = (to_x - w.bbox.x1).max(0.0);
            w.bbox.center_x() <= to_x || (overlap / ww >= 0.35)
        })
        .collect()
}

/// Filter empty, invalid, low-confidence, window chrome, or floating-action-button OCR noise.
pub fn filter_noise_lines(
    raw_lines: &[OcrLine],
    image_width: u32,
    image_height: u32,
    config: &ClusterConfig,
) -> Vec<OcrLine> {
    let w = image_width as f64;
    let h = image_height as f64;
    let mut lines: Vec<OcrLine> = raw_lines
        .iter()
        .filter(|line| {
            let trimmed = line.text.trim();
            !trimmed.is_empty() && line.bbox.is_valid() && line.score >= config.min_score
        })
        .cloned()
        .collect();

    if w <= 0.0 || h <= 0.0 || lines.is_empty() {
        return lines;
    }

    let mut effective_right = w;
    if config.filter_window_chrome {
        let (without_sidebars, content_right) = strip_side_toolbars(&lines, w, h);
        lines = without_sidebars;
        effective_right = content_right;
    }

    if config.filter_floating_buttons {
        lines.retain(|line| !is_bottom_right_floating_button(line, effective_right, h));
    }

    if config.filter_window_chrome {
        lines = strip_top_chrome(&lines, effective_right, h);
    }

    lines
}

fn non_ws_char_count(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

fn is_cjk_ideograph(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2A6DF}'
    )
}

fn estimate_body_line_height(lines: &[OcrLine], ref_width: f64) -> f64 {
    let mut wide_heights: Vec<f64> = lines
        .iter()
        .filter(|l| l.bbox.width() >= 0.15 * ref_width)
        .map(|l| l.bbox.height())
        .collect();
    if wide_heights.len() >= 2 {
        return percentile(&mut wide_heights, 0.50).max(1.0);
    }
    let mut all_heights: Vec<f64> = lines.iter().map(|l| l.bbox.height()).collect();
    percentile(&mut all_heights, 0.50).max(1.0)
}

/// Merge overlapping 1D `[start, end]` intervals into sorted disjoint bands.
fn merge_intervals(mut intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if intervals.is_empty() {
        return Vec::new();
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(intervals.len());
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

fn select_body_band_lines(src: &[OcrLine], h: f64) -> Vec<&OcrLine> {
    let filtered: Vec<&OcrLine> = src.iter().filter(|l| l.bbox.y2 > 0.06 * h).collect();
    if filtered.len() >= 4 {
        filtered
    } else {
        src.iter().collect()
    }
}

/// Detect and strip narrow UI toolbars (e.g. AppBao right sidebar or narrow left icon rail)
/// separated from the main reading content by a clear vertical blank gutter.
/// Returns `(filtered_lines, effective_content_right_x)`.
fn strip_side_toolbars(lines: &[OcrLine], w: f64, h: f64) -> (Vec<OcrLine>, f64) {
    if lines.len() < 4 || w < 300.0 {
        return (lines.to_vec(), w);
    }

    let ref_h = estimate_body_line_height(lines, w);
    let mut remaining = lines.to_vec();
    let mut effective_right = w;

    // 1. Peel narrow right-edge UI toolbars inward.
    loop {
        let probe = select_body_band_lines(&remaining, h);
        let bands = merge_intervals(probe.iter().map(|l| (l.bbox.x1, l.bbox.x2)).collect());
        if bands.len() < 2 {
            break;
        }
        let right_band = bands[bands.len() - 1];
        let prev_band = bands[bands.len() - 2];
        let band_w = right_band.1 - right_band.0;
        let gutter = right_band.0 - prev_band.1;

        let geometry_ok = right_band.0 >= 0.85 * w
            && right_band.1 >= 0.93 * w
            && band_w <= 0.10 * w
            && prev_band.1 >= 0.55 * w
            && gutter >= (0.02 * w).max(1.5 * ref_h);
        if !geometry_ok {
            break;
        }

        let band_lines: Vec<&OcrLine> = probe
            .iter()
            .copied()
            .filter(|l| l.bbox.x1 >= right_band.0 - 1.0)
            .collect();
        let main_lines: Vec<&OcrLine> = probe
            .iter()
            .copied()
            .filter(|l| l.bbox.x2 <= prev_band.1 + 1.0)
            .collect();

        if !is_edge_toolbar_band(&band_lines, &main_lines, w, ref_h, false) {
            break;
        }

        let cut_x = right_band.0 - 2.0;
        remaining.retain(|l| l.bbox.x1 < cut_x);
        effective_right = effective_right.min(right_band.0);
    }

    // 2. Peel narrow left-edge UI icon rails inward (conservative to protect left-page titles).
    loop {
        let probe = select_body_band_lines(&remaining, h);
        let bands = merge_intervals(probe.iter().map(|l| (l.bbox.x1, l.bbox.x2)).collect());
        if bands.len() < 2 {
            break;
        }
        let left_band = bands[0];
        let next_band = bands[1];
        let band_w = left_band.1 - left_band.0;
        let gutter = next_band.0 - left_band.1;

        let geometry_ok = left_band.0 <= 0.07 * w
            && left_band.1 <= 0.15 * w
            && band_w <= 0.10 * w
            && next_band.0 <= 0.40 * w
            && gutter >= (0.02 * w).max(1.5 * ref_h);
        if !geometry_ok {
            break;
        }

        let band_lines: Vec<&OcrLine> = probe
            .iter()
            .copied()
            .filter(|l| l.bbox.x2 <= left_band.1 + 1.0)
            .collect();
        let main_lines: Vec<&OcrLine> = probe
            .iter()
            .copied()
            .filter(|l| l.bbox.x1 >= next_band.0 - 1.0)
            .collect();

        if !is_edge_toolbar_band(&band_lines, &main_lines, w, ref_h, true) {
            break;
        }

        let cut_x = left_band.1 + 2.0;
        remaining.retain(|l| l.bbox.x2 > cut_x);
    }

    (remaining, effective_right)
}

fn is_edge_toolbar_band(
    band_lines: &[&OcrLine],
    main_lines: &[&OcrLine],
    w: f64,
    ref_h: f64,
    is_left_edge: bool,
) -> bool {
    if band_lines.is_empty() || main_lines.len() < 2 {
        return false;
    }

    let band_max_w = band_lines
        .iter()
        .map(|l| l.bbox.width())
        .fold(0.0_f64, f64::max);
    let main_max_w = main_lines
        .iter()
        .map(|l| l.bbox.width())
        .fold(0.0_f64, f64::max);
    if main_max_w < 2.5 * band_max_w || band_max_w > 0.10 * w {
        return false;
    }

    let all_short_labels = band_lines
        .iter()
        .all(|l| l.bbox.width() <= 0.10 * w && non_ws_char_count(l.text.trim()) <= 8);
    if !all_short_labels {
        return false;
    }

    let mut band_heights: Vec<f64> = band_lines.iter().map(|l| l.bbox.height()).collect();
    let band_median_h = percentile(&mut band_heights, 0.50);
    let band_max_h = band_heights.iter().copied().fold(0.0_f64, f64::max);

    if is_left_edge {
        // Extra strict on the left edge so single short titles/headings are never stripped.
        band_lines.len() >= 2 && band_median_h <= 0.95 * ref_h && band_max_h <= 1.15 * ref_h
    } else if band_lines.len() >= 2 {
        band_median_h <= 1.05 * ref_h
    } else {
        band_max_h < 0.85 * ref_h && non_ws_char_count(band_lines[0].text.trim()) <= 4
    }
}

/// Detect bottom-right floating action buttons (`AI`, `听`, `： At,`, `At,`, etc.).
fn is_bottom_right_floating_button(line: &OcrLine, effective_right: f64, h: f64) -> bool {
    if effective_right <= 0.0 || h <= 0.0 {
        return false;
    }
    let in_bottom_right = line.bbox.x1 > 0.80 * effective_right
        && line.bbox.x2 > 0.85 * effective_right
        && line.bbox.y1 > 0.72 * h;
    let very_narrow = line.bbox.width() < 0.085 * effective_right;
    if !in_bottom_right || !very_narrow {
        return false;
    }

    let trimmed = line.text.trim();
    let non_ws: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if non_ws.is_empty() {
        return true;
    }
    let cjk_count = non_ws.iter().filter(|&&c| is_cjk_ideograph(c)).count();
    let alnum_count = non_ws.iter().filter(|&&c| c.is_alphanumeric()).count();

    // Short non-CJK / symbol / ASCII OCR reads from circular AI/audio badges (e.g. `AI`, `At,`, `： At,`).
    if cjk_count == 0
        && non_ws.len() <= 6
        && alnum_count <= 3
        && !(non_ws.len() == 1 && ends_with_sentence_terminal(trimmed))
    {
        return true;
    }

    // Known short CJK floating controls (`听`, `听书`, `目录`, `设置`).
    let compact: String = non_ws.iter().collect();
    if matches!(compact.as_str(), "听" | "听书" | "目录" | "设置") {
        return true;
    }

    // Extreme bottom-right 1–2 char floating badge.
    line.bbox.x1 > 0.84 * effective_right
        && line.bbox.width() < 0.075 * effective_right
        && non_ws.len() <= 2
}

/// Filter window title bar and sparse top toolbars separated from body text by a large vertical gap,
/// while preserving chapter titles and normal body lines near the top of borderless editors.
fn strip_top_chrome(lines: &[OcrLine], effective_right: f64, h: f64) -> Vec<OcrLine> {
    if lines.len() < 5 || effective_right <= 0.0 || h < 200.0 {
        return lines.to_vec();
    }

    // Estimate body height from lines below the top chrome zone so toolbar fonts don't skew it.
    let lower_lines: Vec<OcrLine> = lines
        .iter()
        .filter(|l| l.bbox.y1 > 0.14 * h)
        .cloned()
        .collect();
    let ref_h = if lower_lines.len() >= 3 {
        estimate_body_line_height(&lower_lines, effective_right)
    } else {
        estimate_body_line_height(lines, effective_right)
    };

    // Group vertically overlapping lines into horizontal rows sorted top-to-bottom.
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| {
        lines[a]
            .bbox
            .y1
            .total_cmp(&lines[b].bbox.y1)
            .then_with(|| lines[a].bbox.x1.total_cmp(&lines[b].bbox.x1))
    });

    struct YRow {
        y1: f64,
        y2: f64,
        indices: Vec<usize>,
    }
    let mut rows: Vec<YRow> = Vec::new();
    for idx in order {
        let bbox = lines[idx].bbox;
        if let Some(last) = rows.last_mut() {
            if bbox.y1 <= last.y2 {
                last.y2 = last.y2.max(bbox.y2);
                last.indices.push(idx);
                continue;
            }
        }
        rows.push(YRow {
            y1: bbox.y1,
            y2: bbox.y2,
            indices: vec![idx],
        });
    }

    if rows.len() < 2 {
        return lines.to_vec();
    }

    let Some(deepest_top_row) = rows.iter().rposition(|r| r.y2 <= 0.14 * h) else {
        return lines.to_vec();
    };

    for cut in (0..=deepest_top_row).rev() {
        if cut + 1 >= rows.len() {
            continue;
        }
        let top_count: usize = rows[..=cut].iter().map(|r| r.indices.len()).sum();
        let below_count = lines.len().saturating_sub(top_count);
        if below_count < 4 || top_count >= below_count {
            continue;
        }

        let gap = rows[cut + 1].y1 - rows[cut].y2;
        let required_gap = if rows[cut].y2 <= 0.055 * h {
            (0.025 * h).max(1.2 * ref_h)
        } else {
            (0.045 * h).max(1.8 * ref_h)
        };
        if gap < required_gap {
            continue;
        }

        let all_rows_look_like_chrome = rows[..=cut].iter().all(|row| {
            let row_lines: Vec<&OcrLine> = row.indices.iter().map(|&i| &lines[i]).collect();
            is_top_chrome_row(&row_lines, row.y2, effective_right, h, ref_h)
        });
        if !all_rows_look_like_chrome {
            continue;
        }

        let mut drop_mask = vec![false; lines.len()];
        for row in &rows[..=cut] {
            for &idx in &row.indices {
                drop_mask[idx] = true;
            }
        }
        return lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| (!drop_mask[i]).then_some(l.clone()))
            .collect();
    }

    lines.to_vec()
}

fn is_top_chrome_row(
    row_lines: &[&OcrLine],
    row_y2: f64,
    effective_right: f64,
    h: f64,
    ref_h: f64,
) -> bool {
    if row_lines.is_empty() {
        return false;
    }

    // Never classify a row containing a wide tall chapter heading as UI chrome.
    let has_chapter_heading = row_lines
        .iter()
        .any(|l| l.bbox.height() > 1.25 * ref_h && l.bbox.width() > 0.12 * effective_right);
    if has_chapter_heading {
        return false;
    }

    let mut heights: Vec<f64> = row_lines.iter().map(|l| l.bbox.height()).collect();
    let row_median_h = percentile(&mut heights, 0.50);
    let row_max_w = row_lines
        .iter()
        .map(|l| l.bbox.width())
        .fold(0.0_f64, f64::max);

    // 1. OS/app window title bar in the very top strip.
    if row_y2 <= 0.055 * h
        && row_median_h <= 1.15 * ref_h
        && (row_median_h <= 0.90 * ref_h
            || row_max_w < 0.35 * effective_right
            || row_lines.len() >= 2)
    {
        return true;
    }

    // 2. Small-font running header or reading toolbar.
    if row_median_h <= 0.85 * ref_h {
        return true;
    }

    // 3. Sparse multi-item toolbar row (distinct from symmetric dual-column body lines).
    if row_lines.len() >= 2 && row_median_h <= 1.05 * ref_h {
        let mid_x = effective_right * 0.5;
        let all_left_half = row_lines.iter().all(|l| l.bbox.center_x() < mid_x);
        let all_right_half = row_lines.iter().all(|l| l.bbox.center_x() >= mid_x);
        let narrow_count = row_lines
            .iter()
            .filter(|l| l.bbox.width() < 0.15 * effective_right)
            .count();
        if row_lines.len() >= 3
            || all_left_half
            || all_right_half
            || narrow_count * 2 >= row_lines.len()
        {
            return true;
        }
    }

    false
}

/// Detect whether the page has a two-column spread using horizontal projection histograms.
pub fn detect_columns(
    lines: &[OcrLine],
    image_width: u32,
    image_height: u32,
    config: &ClusterConfig,
) -> ColumnLayout {
    if lines.len() < 4 || image_width < 200 {
        return ColumnLayout {
            is_dual_column: false,
            split_x: None,
            left_lines: lines.to_vec(),
            right_lines: Vec::new(),
        };
    }

    // First attempt with all lines; if headers/footers span the gutter, retry using body band.
    let split = find_gutter_split(lines, image_width, config).or_else(|| {
        if lines.len() >= 8 && image_height > 0 {
            let h = image_height as f64;
            let body_lines: Vec<OcrLine> = lines
                .iter()
                .filter(|l| l.bbox.center_y() >= 0.07 * h && l.bbox.center_y() <= 0.93 * h)
                .cloned()
                .collect();
            if body_lines.len() >= 4 {
                return find_gutter_split(&body_lines, image_width, config);
            }
        }
        None
    });

    let Some(split_x) = split else {
        return ColumnLayout {
            is_dual_column: false,
            split_x: None,
            left_lines: lines.to_vec(),
            right_lines: Vec::new(),
        };
    };

    let mut left_lines = Vec::new();
    let mut right_lines = Vec::new();
    for line in lines {
        if line.bbox.center_x() < split_x {
            left_lines.push(line.clone());
        } else {
            right_lines.push(line.clone());
        }
    }

    // Both columns must contain meaningful text volume to confirm dual-column layout.
    let min_col_lines = ((lines.len() as f64 * 0.15).ceil() as usize).max(2);
    if left_lines.len() >= min_col_lines && right_lines.len() >= min_col_lines {
        ColumnLayout {
            is_dual_column: true,
            split_x: Some(split_x),
            left_lines,
            right_lines,
        }
    } else {
        ColumnLayout {
            is_dual_column: false,
            split_x: None,
            left_lines: lines.to_vec(),
            right_lines: Vec::new(),
        }
    }
}

fn find_gutter_split(lines: &[OcrLine], image_width: u32, config: &ClusterConfig) -> Option<f64> {
    let bins = (image_width as usize).clamp(200, 1200);
    let bin_w = image_width as f64 / bins as f64;
    let mut hist = vec![0usize; bins];

    for line in lines {
        let b0 = ((line.bbox.x1 / bin_w).floor() as isize).clamp(0, (bins - 1) as isize) as usize;
        let b1 = ((line.bbox.x2 / bin_w).ceil() as isize).clamp(0, bins as isize) as usize;
        for slot in &mut hist[b0..b1.max(b0 + 1).min(bins)] {
            *slot += 1;
        }
    }

    let search_start = ((config.gutter_min_ratio * bins as f64).floor() as usize).min(bins);
    let search_end = ((config.gutter_max_ratio * bins as f64).ceil() as usize).min(bins);
    let min_gutter_bins = ((config.min_gutter_width_ratio * bins as f64).ceil() as usize).max(1);
    let mid_bin = bins as f64 * 0.5;

    let mut best_run: Option<(usize, usize)> = None;
    let mut i = search_start;
    while i < search_end {
        if hist[i] == 0 {
            let start = i;
            while i < search_end && hist[i] == 0 {
                i += 1;
            }
            let len = i - start;
            if len >= min_gutter_bins {
                best_run = match best_run {
                    None => Some((start, i)),
                    Some((bs, be)) => {
                        let best_len = be - bs;
                        let cur_dist = ((start + i) as f64 * 0.5 - mid_bin).abs();
                        let best_dist = ((bs + be) as f64 * 0.5 - mid_bin).abs();
                        if len > best_len || (len == best_len && cur_dist < best_dist) {
                            Some((start, i))
                        } else {
                            Some((bs, be))
                        }
                    }
                };
            }
        } else {
            i += 1;
        }
    }

    best_run.map(|(s, e)| ((s + e) as f64 * 0.5) * bin_w)
}

/// Merge fragments on the same logical line within a single column.
/// Fragments are merged left-to-right only when they share strong vertical overlap,
/// compatible line heights, and a bounded horizontal gap (never jumping across wide whitespace).
pub fn merge_same_line_fragments(lines: &[OcrLine], config: &ClusterConfig) -> Vec<OcrLine> {
    if lines.is_empty() {
        return Vec::new();
    }

    let mut sorted = lines.to_vec();
    sorted.sort_by(|a, b| {
        a.bbox
            .x1
            .total_cmp(&b.bbox.x1)
            .then_with(|| a.bbox.center_y().total_cmp(&b.bbox.center_y()))
    });

    let mut groups: Vec<Vec<OcrLine>> = Vec::new();

    for line in sorted {
        let line_h = line.bbox.height();
        let mut matched_group: Option<usize> = None;
        let mut best_match: Option<(f64, f64)> = None;

        for (idx, group) in groups.iter().enumerate() {
            let group_rect = group
                .iter()
                .skip(1)
                .fold(group[0].bbox, |acc, item| acc.union(&item.bbox));
            let overlap = group_rect.vertical_overlap_ratio(&line.bbox);
            if overlap <= config.same_line_overlap_ratio {
                continue;
            }

            let avg_h = group.iter().map(|g| g.bbox.height()).sum::<f64>() / group.len() as f64;
            let min_h = avg_h.min(line_h);
            let max_h = avg_h.max(line_h);
            if min_h <= 0.0 || max_h / min_h > config.same_line_max_height_ratio {
                continue;
            }

            let horiz_gap = (line.bbox.x1 - group_rect.x2).max(0.0);
            if horiz_gap > config.same_line_max_gap_mult * max_h {
                continue;
            }

            let better = match best_match {
                None => true,
                Some((best_ov, best_gap)) => {
                    overlap > best_ov + 1e-6
                        || ((overlap - best_ov).abs() <= 1e-6 && horiz_gap < best_gap)
                }
            };
            if better {
                best_match = Some((overlap, horiz_gap));
                matched_group = Some(idx);
            }
        }

        if let Some(idx) = matched_group {
            groups[idx].push(line);
        } else {
            groups.push(vec![line]);
        }
    }

    let mut merged: Vec<OcrLine> = groups
        .into_iter()
        .map(|mut group| {
            group.sort_by(|a, b| a.bbox.x1.total_cmp(&b.bbox.x1));
            let texts: Vec<&str> = group.iter().map(|g| g.text.as_str()).collect();
            let text = join_ocr_tokens(&texts);
            let bbox = group
                .iter()
                .skip(1)
                .fold(group[0].bbox, |acc, item| acc.union(&item.bbox));
            let score = group.iter().map(|g| g.score).sum::<f32>() / group.len() as f32;

            // Merge word-level boxes sorted by `x1` when any fragment carries word boxes.
            let any_words = group.iter().any(|g| !g.words.is_empty());
            let mut words = Vec::new();
            if any_words {
                for g in &group {
                    if !g.words.is_empty() {
                        words.extend(g.words.iter().cloned());
                    } else {
                        words.extend(synthesize_char_words(&g.text, g.bbox));
                    }
                }
                words.sort_by(|a, b| a.bbox.x1.total_cmp(&b.bbox.x1));
            }

            OcrLine {
                text,
                bbox,
                score,
                words,
            }
        })
        .collect();

    merged.sort_by(|a, b| {
        a.bbox
            .y1
            .total_cmp(&b.bbox.y1)
            .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
    });
    merged
}

/// Compute column typography statistics (`H`, `G`, `col_left`, `col_right`, `char_w`).
/// Statistics are derived from body-like lines only and exclude overlapping (`gap <= 0`) artifacts.
pub fn compute_column_stats(lines: &[OcrLine]) -> Option<ColumnStats> {
    if lines.is_empty() {
        return None;
    }

    let max_width = lines
        .iter()
        .map(|l| l.bbox.width())
        .fold(0.0_f64, f64::max);

    let mut rough_heights: Vec<f64> = lines
        .iter()
        .filter(|l| l.bbox.width() >= 0.35 * max_width)
        .map(|l| l.bbox.height())
        .collect();
    if rough_heights.len() < 2 {
        rough_heights = lines.iter().map(|l| l.bbox.height()).collect();
    }
    let rough_h = percentile(&mut rough_heights, 0.50).max(1.0);

    let body_lines: Vec<&OcrLine> = lines
        .iter()
        .filter(|l| {
            let h = l.bbox.height();
            h >= 0.65 * rough_h && h <= 1.35 * rough_h && l.bbox.width() >= 0.25 * max_width
        })
        .collect();

    let mut stat_lines: Vec<&OcrLine> = if body_lines.len() >= 2 {
        body_lines
    } else {
        lines.iter().collect()
    };
    stat_lines.sort_by(|a, b| {
        a.bbox
            .y1
            .total_cmp(&b.bbox.y1)
            .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
    });

    let mut heights: Vec<f64> = stat_lines.iter().map(|l| l.bbox.height()).collect();
    let median_height = percentile(&mut heights, 0.50).max(1.0);

    let mut x1s: Vec<f64> = stat_lines.iter().map(|l| l.bbox.x1).collect();
    let mut x2s: Vec<f64> = stat_lines.iter().map(|l| l.bbox.x2).collect();
    let col_left = percentile(&mut x1s, 0.10);
    let col_right = percentile(&mut x2s, 0.90);

    let signed_gaps: Vec<f64> = stat_lines
        .windows(2)
        .map(|w| w[1].bbox.y1 - w[0].bbox.y2)
        .collect();

    // Exclude overlapping artifacts (`gap <= 0`) and obvious large paragraph/section jumps (`> 2*H`).
    let mut regular_gaps: Vec<f64> = signed_gaps
        .iter()
        .copied()
        .filter(|&g| g > 0.0 && g <= 2.0 * median_height)
        .collect();

    let touching_zero_count = signed_gaps
        .iter()
        .filter(|&&g| (-0.5..=0.0).contains(&g))
        .count();
    let mostly_touching = !signed_gaps.is_empty()
        && touching_zero_count * 2 >= signed_gaps.len()
        && touching_zero_count >= 2;

    let typical_gap = if !regular_gaps.is_empty() && !mostly_touching {
        percentile(&mut regular_gaps, 0.25)
    } else if mostly_touching {
        0.0
    } else {
        0.35 * median_height
    };

    Some(ColumnStats {
        median_height,
        typical_gap,
        col_left,
        col_right,
        char_width: median_height,
    })
}

/// Determine whether a paragraph boundary exists between consecutive lines `upper` and `lower`.
pub fn detect_paragraph_boundary(
    upper: &OcrLine,
    lower: &OcrLine,
    stats: &ColumnStats,
    config: &ClusterConfig,
) -> Option<BoundaryReason> {
    // 1. Paragraph spacing jump
    let gap = lower.bbox.y1 - upper.bbox.y2;
    let gap_threshold =
        (config.gap_jump_mult * stats.typical_gap).max(config.gap_height_mult * stats.median_height);
    if gap > gap_threshold {
        return Some(BoundaryReason::LineGapJump);
    }

    // 2. Font-size jump (e.g., chapter heading vs body text)
    if (lower.bbox.height() - upper.bbox.height()).abs()
        > config.font_size_jump_mult * stats.median_height
    {
        return Some(BoundaryReason::FontSizeChange);
    }

    // 3. First-line indentation (e.g., 2-char Chinese paragraph indent)
    if (lower.bbox.x1 - stats.col_left) >= config.first_line_indent_mult * stats.char_width {
        return Some(BoundaryReason::FirstLineIndent);
    }

    // 4. Short terminal line ending a sentence (common in WeRead without first-line indent)
    let upper_short =
        (stats.col_right - upper.bbox.x2) >= config.short_line_right_margin_mult * stats.char_width;
    if upper_short && ends_with_sentence_terminal(&upper.text) {
        return Some(BoundaryReason::ShortTerminalLine);
    }

    None
}

/// Check if a line ends with sentence-terminating punctuation.
pub fn ends_with_sentence_terminal(text: &str) -> bool {
    let trimmed = text.trim_end();
    let Some(last) = trimmed.chars().last() else {
        return false;
    };
    matches!(
        last,
        '。' | '？' | '！' | '”' | '』' | '」' | '…' | '.' | '?' | '!'
    )
}

fn find_hit_line(
    lines: &[OcrLine],
    stats: &ColumnStats,
    rx: f64,
    ry: f64,
    config: &ClusterConfig,
) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }

    // 1. Direct bbox hit (with small 2px forgiveness)
    let mut direct: Option<(usize, f64)> = None;
    for (i, line) in lines.iter().enumerate() {
        if line.bbox.contains_point(rx, ry, 2.0) {
            let d = (line.bbox.center_y() - ry).abs() + (line.bbox.center_x() - rx).abs() * 0.1;
            if direct.map_or(true, |(_, best)| d < best) {
                direct = Some((i, d));
            }
        }
    }
    if let Some((idx, _)) = direct {
        return Some(idx);
    }

    // 2. Click in inter-line gap or near line end within column horizontal bounds
    let horiz_margin = stats.char_width * 2.5;
    if rx < stats.col_left - horiz_margin || rx > stats.col_right + horiz_margin {
        return None;
    }

    let max_vdist = config.hit_vertical_tolerance_mult * stats.median_height;
    let mut nearest: Option<(usize, f64)> = None;
    for (i, line) in lines.iter().enumerate() {
        let vdist = if ry < line.bbox.y1 {
            line.bbox.y1 - ry
        } else if ry > line.bbox.y2 {
            ry - line.bbox.y2
        } else {
            0.0
        };
        if vdist <= max_vdist && nearest.map_or(true, |(_, best)| vdist < best) {
            nearest = Some((i, vdist));
        }
    }

    nearest.map(|(idx, _)| idx)
}

fn expand_paragraph_range(
    lines: &[OcrLine],
    stats: &ColumnStats,
    hit_idx: usize,
    config: &ClusterConfig,
) -> (usize, usize) {
    let mut start = hit_idx;
    while start > 0 {
        if detect_paragraph_boundary(&lines[start - 1], &lines[start], stats, config).is_some() {
            break;
        }
        start -= 1;
    }

    let mut end = hit_idx;
    while end + 1 < lines.len() {
        if detect_paragraph_boundary(&lines[end], &lines[end + 1], stats, config).is_some() {
            break;
        }
        end += 1;
    }

    (start, end)
}

fn build_page_context(
    left_lines: &[OcrLine],
    left_stats: Option<&ColumnStats>,
    right_lines: &[OcrLine],
    right_stats: Option<&ColumnStats>,
    config: &ClusterConfig,
    stitch_cross_column: bool,
) -> String {
    let mut left_paragraphs = left_stats
        .map(|stats| column_to_paragraphs(left_lines, stats, config))
        .unwrap_or_default();
    let mut right_paragraphs = right_stats
        .map(|stats| column_to_paragraphs(right_lines, stats, config))
        .unwrap_or_default();

    if stitch_cross_column && !left_paragraphs.is_empty() && !right_paragraphs.is_empty() {
        let right_first = right_paragraphs.remove(0);
        if let Some(left_last) = left_paragraphs.last_mut() {
            *left_last = join_ocr_tokens(&[left_last.as_str(), right_first.as_str()]);
        }
    }

    left_paragraphs.extend(right_paragraphs);
    left_paragraphs.join("\n\n")
}

fn column_to_paragraphs(
    lines: &[OcrLine],
    stats: &ColumnStats,
    config: &ClusterConfig,
) -> Vec<String> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut current: Vec<&str> = vec![lines[0].text.as_str()];
    for i in 1..lines.len() {
        if detect_paragraph_boundary(&lines[i - 1], &lines[i], stats, config).is_some() {
            out.push(join_ocr_tokens(&current));
            current.clear();
        }
        current.push(lines[i].text.as_str());
    }
    if !current.is_empty() {
        out.push(join_ocr_tokens(&current));
    }
    out
}

fn percentile(values: &mut [f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let clamped = p.clamp(0.0, 1.0);
    let pos = clamped * (values.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        values[lo]
    } else {
        let frac = pos - lo as f64;
        values[lo] * (1.0 - frac) + values[hi] * frac
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x1: f64, y1: f64, x2: f64, y2: f64) -> OcrLine {
        OcrLine {
            text: text.to_string(),
            bbox: Rect::new(x1, y1, x2, y2),
            score: 0.95,
            words: Vec::new(),
        }
    }

    #[test]
    fn dual_column_isolates_left_and_right_same_y_lines() {
        // 1200x800 dual-column page: left column [80..540], gutter [540..660], right column [660..1120]
        let lines = vec![
            line("左栏第一段第一行文字内容很长很完整", 128.0, 100.0, 540.0, 124.0),
            line("左栏第一段第二行继续叙述直到结束。", 80.0, 134.0, 440.0, 158.0),
            line("左栏第二段从这里重新首行缩进开始", 128.0, 168.0, 540.0, 192.0),
            line("左栏第二段第二行内容。", 80.0, 202.0, 380.0, 226.0),
            line("右栏第一段第一行与左栏处于相同高度", 708.0, 100.0, 1120.0, 124.0),
            line("右栏第一段第二行内容绝对不应拼到左栏。", 660.0, 134.0, 1020.0, 158.0),
            line("右栏第二段第一行正常开始", 708.0, 168.0, 1120.0, 192.0),
            line("右栏第二段第二行结束。", 660.0, 202.0, 960.0, 226.0),
        ];

        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 1200, 800, &cfg);
        assert!(page.is_dual_column);
        let split_x = page.split_x.expect("should detect gutter");
        assert!(split_x > 540.0 && split_x < 660.0, "split_x={split_x}");

        // Click left column first paragraph
        let left_hit = page.hit_paragraph(250.0, 112.0, &cfg).expect("hit left");
        assert_eq!(left_hit.column, ColumnSide::Left);
        assert_eq!(
            left_hit.paragraph_text,
            "左栏第一段第一行文字内容很长很完整左栏第一段第二行继续叙述直到结束。"
        );
        assert_eq!(left_hit.line_range, (0, 1));

        // Click right column first paragraph
        let right_hit = page.hit_paragraph(800.0, 145.0, &cfg).expect("hit right");
        assert_eq!(right_hit.column, ColumnSide::Right);
        assert_eq!(
            right_hit.paragraph_text,
            "右栏第一段第一行与左栏处于相同高度右栏第一段第二行内容绝对不应拼到左栏。"
        );
        assert_eq!(right_hit.line_range, (0, 1));

        // Reading-order page context has left paragraphs followed by right paragraphs
        let left_pos = page.page_context.find("左栏第二段").unwrap();
        let right_pos = page.page_context.find("右栏第一段").unwrap();
        assert!(left_pos < right_pos);
    }

    #[test]
    fn single_column_does_not_falsely_split() {
        let lines = vec![
            line("这是一篇单栏排版的正文第一行跨越了画面中央区域。", 100.0, 100.0, 900.0, 124.0),
            line("这是第二行内容同样横跨中间位置没有任何分栏沟槽。", 100.0, 134.0, 900.0, 158.0),
            line("这是第三行内容继续填满整行宽度用于测试单栏检测。", 100.0, 168.0, 900.0, 192.0),
            line("这是第四行内容结束本段。", 100.0, 202.0, 500.0, 226.0),
        ];

        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 1000, 700, &cfg);
        assert!(!page.is_dual_column);
        assert!(page.split_x.is_none());

        let hit = page.hit_paragraph(450.0, 140.0, &cfg).expect("hit single");
        assert_eq!(hit.column, ColumnSide::Single);
        assert_eq!(hit.line_range, (0, 3));
    }

    #[test]
    fn same_line_fragments_merge_left_to_right() {
        // Simulate dashed underline or English token splitting a line into 3 fragments
        let lines = vec![
            line("2026年", 290.0, 102.0, 360.0, 124.0),
            line("我们将在", 100.0, 100.0, 280.0, 124.0),
            line("发布新版本。", 370.0, 101.0, 520.0, 125.0),
            line("第二行正文内容很长很完整用于构成段落。", 100.0, 134.0, 540.0, 158.0),
        ];

        let cfg = ClusterConfig::default();
        let merged = merge_same_line_fragments(&lines, &cfg);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].text, "我们将在2026年发布新版本。");
        assert!((merged[0].bbox.x1 - 100.0).abs() < 1e-6);
        assert!((merged[0].bbox.x2 - 520.0).abs() < 1e-6);
    }

    #[test]
    fn boundary_rule_line_gap_jump() {
        // Regular line gap = 10px, line height = 24px -> threshold = max(15.5, 13.2) = 15.5px
        // Gap between line 1 and line 2 = 28px -> must split
        let lines = vec![
            line("第一段第一行文字", 80.0, 100.0, 500.0, 124.0),
            line("第一段第二行文字", 80.0, 134.0, 500.0, 158.0),
            line("第二段第一行文字", 80.0, 186.0, 500.0, 210.0),
            line("第二段第二行文字", 80.0, 220.0, 500.0, 244.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 600, 600, &cfg);

        let hit1 = page.hit_paragraph(200.0, 110.0, &cfg).unwrap();
        assert_eq!(hit1.line_range, (0, 1));

        let hit2 = page.hit_paragraph(200.0, 230.0, &cfg).unwrap();
        assert_eq!(hit2.line_range, (2, 3));
    }

    #[test]
    fn boundary_rule_font_size_jump_heading_vs_body() {
        // Heading height = 38px, body height = 22px -> |38-22| = 16 > 0.35 * 22 = 7.7 -> split!
        let lines = vec![
            line("第三章 认知的边界", 80.0, 80.0, 360.0, 118.0),
            line("正文第一行从这里开始并且占满整行宽度", 80.0, 128.0, 520.0, 150.0),
            line("正文第二行紧跟其后继续讨论相关概念", 80.0, 160.0, 520.0, 182.0),
            line("正文第三行继续补充论据。", 80.0, 192.0, 360.0, 214.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 600, 600, &cfg);

        let heading = page.hit_paragraph(150.0, 95.0, &cfg).unwrap();
        assert_eq!(heading.line_range, (0, 0));
        assert_eq!(heading.paragraph_text, "第三章 认知的边界");

        let body = page.hit_paragraph(150.0, 170.0, &cfg).unwrap();
        assert_eq!(body.line_range, (1, 3));
    }

    #[test]
    fn boundary_rule_first_line_indent() {
        // Line height = 24px -> char_w = 24, indent threshold = 1.3 * 24 = 31.2px
        // Regular x1 = 80, indented x1 = 128 (delta = 48 >= 31.2) -> split!
        let lines = vec![
            line("第一段首行缩进两字符开始讲述故事", 128.0, 100.0, 520.0, 124.0),
            line("第一段第二行顶格写满整行没有留白", 80.0, 134.0, 520.0, 158.0),
            line("第二段首行再次缩进两字符开启新段", 128.0, 168.0, 520.0, 192.0),
            line("第二段第二行顶格继续叙述。", 80.0, 202.0, 420.0, 226.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 600, 600, &cfg);

        let p1 = page.hit_paragraph(200.0, 145.0, &cfg).unwrap();
        assert_eq!(p1.line_range, (0, 1));

        let p2 = page.hit_paragraph(200.0, 180.0, &cfg).unwrap();
        assert_eq!(p2.line_range, (2, 3));
    }

    #[test]
    fn boundary_rule_short_terminal_line_without_indent() {
        // WeRead style: NO first-line indent and uniform line spacing,
        // but paragraph 1 ends with a short line ending in `。` (col_right=520, x2=380 -> margin 140 >= 2.2*24=52.8)
        let lines = vec![
            line("第一段第一行顶格开始并且排满右侧边缘", 80.0, 100.0, 520.0, 124.0),
            line("第一段第二行很短就结束了。”", 80.0, 134.0, 380.0, 158.0),
            line("第二段没有缩进也没有加大段距但属于新段", 80.0, 168.0, 520.0, 192.0),
            line("第二段第二行继续展开分析。", 80.0, 202.0, 400.0, 226.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 600, 600, &cfg);

        let p1 = page.hit_paragraph(200.0, 112.0, &cfg).unwrap();
        assert_eq!(p1.line_range, (0, 1));

        let p2 = page.hit_paragraph(200.0, 180.0, &cfg).unwrap();
        assert_eq!(p2.line_range, (2, 3));
    }

    #[test]
    fn click_in_interline_gap_hits_nearest_and_filters_floating_buttons() {
        let lines = vec![
            line("第一行文字在这里", 80.0, 100.0, 500.0, 124.0),
            line("第二行文字在这里。", 80.0, 136.0, 380.0, 160.0),
            // Floating action button in bottom-right corner
            line("AI", 920.0, 660.0, 960.0, 690.0),
            line("听", 920.0, 710.0, 960.0, 740.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 1000, 800, &cfg);
        assert_eq!(page.left_lines.len(), 2, "floating buttons should be filtered");

        // Click in the 12px gap between y=124 and y=136
        let hit = page.hit_paragraph(200.0, 130.0, &cfg).expect("gap click hits");
        assert_eq!(hit.line_range, (0, 1));

        // Click far outside text area returns None
        assert!(page.hit_paragraph(900.0, 700.0, &cfg).is_none());
    }

    #[test]
    fn widely_separated_single_line_blocks_do_not_merge() {
        let lines = vec![
            line("第一段只有一行。", 80.0, 100.0, 420.0, 124.0),
            line("第二段相隔很远。", 80.0, 210.0, 420.0, 234.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 600, 400, &cfg);
        let hit = page.hit_paragraph(150.0, 112.0, &cfg).unwrap();
        assert_eq!(hit.line_range, (0, 0));
    }

    #[test]
    fn manual_line_range_expansion_updates_text_and_bbox() {
        let lines = vec![
            line("前一段末尾。", 80.0, 100.0, 280.0, 124.0),
            line("中间目标段正文内容在这里。", 80.0, 134.0, 340.0, 158.0),
            line("后一段起始内容在这里展开。", 80.0, 168.0, 500.0, 192.0),
        ];
        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&lines, 600, 400, &cfg);

        let hit = page.hit_paragraph(150.0, 145.0, &cfg).unwrap();
        assert_eq!(hit.line_range, (1, 1));

        let expanded = page
            .build_hit_for_range(hit.column, 0, 2, hit.hit_line_index)
            .unwrap();
        assert_eq!(expanded.line_range, (0, 2));
        assert!(expanded.paragraph_text.contains("前一段末尾。"));
        assert!(expanded.paragraph_text.contains("后一段起始"));
        assert!((expanded.paragraph_bbox.y1 - 100.0).abs() < 1e-6);
        assert!((expanded.paragraph_bbox.y2 - 192.0).abs() < 1e-6);
    }

    #[test]
    fn weread_appbao_1707x985_regression_strips_chrome_and_clusters_paragraphs() {
        // Real Windows.Media.Ocr lines captured from Tencent AppBao running WeRead (1707x985).
        let raw_lines = vec![
            line("令微信读书", 25.0, 17.0, 150.0, 39.0),
            line("源起", 78.0, 237.0, 144.0, 270.0),
            line("本书介绍了目前我对判断和决策的理解，它受到心理", 78.0, 322.0, 736.0, 349.0),
            line("学近几十年来研究成果的影响。然而，本书的中心", 78.0, 371.0, 735.0, 398.0),
            line("思想可以追溯到1969年那个幸运日。当时我在耶路", 78.0, 420.0, 735.0, 446.0),
            line("撒冷希伯来大学心理学系任教。那天，我邀请一位同", 78.0, 469.0, 735.0, 496.0),
            line("事担任研讨会的嘉宾，他就是决策研究领域的后起之", 78.0, 518.0, 736.0, 545.0),
            line("秀阿莫斯·特沃斯基。事实上，他无论做什么都出类", 78.0, 567.0, 736.0, 594.0),
            line("拔萃。我知道我们的相处会扌察出火花。认识阿莫斯的", 78.0, 616.0, 735.0, 643.0),
            line("人大多认为他的聪慧无人能及。他才华横溢，能说会", 78.0, 665.0, 736.0, 692.0),
            line("道，魅力非凡。他还有个天賦，记得住各种有趣的笑", 78.0, 714.0, 736.0, 741.0),
            line("话，并能利用它们来阐明观点。和他相处你永远不会", 78.0, 763.0, 736.0, 790.0),
            line("觉得无聊。那年他32岁，我35岁。", 79.0, 812.0, 487.0, 839.0),
            line("付费", 1311.0, 81.0, 1336.0, 95.0),
            line("/涂鸦模式PenciI笔记模式、丿", 936.0, 87.0, 1319.0, 107.0),
            line("914匕", 1482.0, 83.0, 1551.0, 111.0),
            line("在研讨会上，阿莫斯谈到密歇根大学正在进行的一", 895.0, 219.0, 1524.0, 246.0),
            line("研究项目，该研究要回答的问题是：人类是高明的直", 895.0, 268.0, 1553.0, 295.0),
            line("觉性统计学家吗？我们已经知道，人类是优秀的直觉", 896.0, 317.0, 1553.0, 344.0),
            line("性语法学家：4岁的孩子并不知道语法规则的存在，说", 895.0, 366.0, 1553.0, 393.0),
            line("话时却能毫不费力地遵守语法规则。人类对统计学的", 895.0, 415.0, 1552.0, 441.0),
            line("基本原理也有类似的直觉吗？阿莫斯的答案是有限度", 895.0, 464.0, 1553.0, 491.0),
            line("的是。我们在研讨会上进行了激烈的讨论，最终得出", 896.0, 513.0, 1551.0, 540.0),
            line("结论：更好的答案是有限度的否。", 895.0, 562.0, 1296.0, 588.0),
            line("我和阿莫斯都喜欢这种交流活动，认为直觉性统计是", 895.0, 639.0, 1553.0, 666.0),
            line("个有趣的话题，若是能携手共同探索它，将其乐无", 895.0, 688.0, 1552.0, 715.0),
            line("穷。那个周五，我们在耶路撒冷的里蒙咖啡馆共进", 896.0, 737.0, 1552.0, 764.0),
            line("午餐，那几是波希米亚人和教授们最喜欢去", 895.0, 786.0, 1439.0, 813.0),
            line("： At,", 1420.0, 820.0, 1510.0, 857.0),
            line("我们打算对经验丰富的研究人员进行统计直", 895.0, 835.0, 1439.0, 862.0),
            line("旋转", 1649.0, 219.0, 1685.0, 235.0),
            line("调字体", 1640.0, 321.0, 1694.0, 338.0),
            line("口）", 1653.0, 385.0, 1680.0, 409.0),
            line("小窗", 1649.0, 525.0, 1684.0, 542.0),
            line("隐身", 1650.0, 766.0, 1684.0, 783.0),
            line("囗囗", 1655.0, 831.0, 1679.0, 842.0),
            line("囗囗", 1655.0, 844.0, 1679.0, 855.0),
        ];

        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&raw_lines, 1707, 985, &cfg);

        assert!(page.is_dual_column, "should detect dual-column WeRead spread");
        assert_eq!(
            page.left_lines.len(),
            12,
            "left column should keep heading + 11 body lines only: {:?}",
            page.left_lines
        );
        assert_eq!(page.left_lines[0].text, "源起");
        assert!(
            page.left_lines.iter().all(|l| !l.text.contains("微信读书")),
            "window title bar should be stripped from left column"
        );

        assert_eq!(
            page.right_lines.len(),
            13,
            "right column should keep 13 body lines only: {:?}",
            page.right_lines
        );
        for forbidden in ["付费", "涂鸦模式", "914", "旋转", "调字体", "口）", "小窗", "隐身", "At", "囗囗"] {
            assert!(
                page.right_lines.iter().all(|l| !l.text.contains(forbidden)),
                "chrome token `{forbidden}` leaked into right_lines: {:?}",
                page.right_lines
            );
            assert!(
                !page.page_context.contains(forbidden),
                "chrome token `{forbidden}` leaked into page_context"
            );
        }

        let right_stats = page.right_stats.expect("right stats");
        assert!(
            (right_stats.typical_gap - 22.0).abs() <= 1.0,
            "expected ~22px line gap, got {}",
            right_stats.typical_gap
        );
        assert!(
            right_stats.col_right <= 1560.0,
            "expected right column right edge <= 1560, got {}",
            right_stats.col_right
        );

        // 1. Click right column paragraph 1, line 1 -> must capture all 8 lines cleanly.
        let right_p1 = page
            .hit_paragraph(1100.0, 232.0, &cfg)
            .expect("hit right p1");
        assert_eq!(right_p1.column, ColumnSide::Right);
        assert_eq!(right_p1.line_range, (0, 7));
        assert_eq!(right_p1.column_line_count, 13);
        assert!(right_p1.paragraph_text.starts_with("在研讨会上"));
        assert!(right_p1
            .paragraph_text
            .ends_with("最终得出结论：更好的答案是有限度的否。"));
        assert!(
            right_p1.paragraph_bbox.x2 <= 1560.0,
            "paragraph_bbox.x2 overflowed into sidebar: {}",
            right_p1.paragraph_bbox.x2
        );

        // 2. Click right column paragraph 2 -> must capture all 5 lines cleanly.
        let right_p2 = page
            .hit_paragraph(1100.0, 700.0, &cfg)
            .expect("hit right p2");
        assert_eq!(right_p2.column, ColumnSide::Right);
        assert_eq!(right_p2.line_range, (8, 12));
        assert!(right_p2.paragraph_text.starts_with("我和阿莫斯"));
        assert!(right_p2.paragraph_text.ends_with("统计直"));
        assert!(right_p2.paragraph_bbox.x2 <= 1560.0);

        // 3. Click left column body -> 11 lines, must not swallow heading `源起`.
        let left_body = page
            .hit_paragraph(300.0, 430.0, &cfg)
            .expect("hit left body");
        assert_eq!(left_body.column, ColumnSide::Left);
        assert_eq!(left_body.line_range, (1, 11));
        assert!(left_body.paragraph_text.starts_with("本书介绍了"));
        assert!(left_body.paragraph_text.ends_with("那年他32岁，我35岁。"));
        assert!(!left_body.paragraph_text.contains("源起"));

        // 4. Click left column heading `源起` -> only hits `源起`.
        let heading = page
            .hit_paragraph(110.0, 250.0, &cfg)
            .expect("hit heading");
        assert_eq!(heading.column, ColumnSide::Left);
        assert_eq!(heading.line_range, (0, 0));
        assert_eq!(heading.paragraph_text, "源起");
    }

    #[test]
    fn merge_same_line_fragments_rejects_large_horizontal_gap_and_font_size_mismatch() {
        let cfg = ClusterConfig::default();
        // Distant same-height fragment (gap = 125px > 2.5 * 27 = 67.5px) must NOT merge.
        let wide_gap_lines = vec![
            line("在研讨会上，阿莫斯谈到密歇根大学", 895.0, 219.0, 1524.0, 246.0),
            line("旋转", 1649.0, 219.0, 1685.0, 246.0),
        ];
        let merged_gap = merge_same_line_fragments(&wide_gap_lines, &cfg);
        assert_eq!(merged_gap.len(), 2);

        // Close but different font height (27 / 16 = 1.69 > 1.50) must NOT merge.
        let height_mismatch_lines = vec![
            line("正文片段", 895.0, 219.0, 1020.0, 246.0),
            line("小标", 1030.0, 224.0, 1066.0, 240.0),
        ];
        let merged_height = merge_same_line_fragments(&height_mismatch_lines, &cfg);
        assert_eq!(merged_height.len(), 2);
    }

    #[test]
    fn compute_column_stats_ignores_narrow_noise_and_overlapping_gaps() {
        // Real body lines have H=27, line gap=22px, paragraph gap=51px.
        // Inject narrow/overlapping noise lines to verify stats remain robust.
        let lines = vec![
            line("第一段第一行完整正文文字内容排满整行", 895.0, 219.0, 1553.0, 246.0),
            line("第一段第二行完整正文文字内容排满整行", 895.0, 268.0, 1553.0, 295.0),
            line("口）", 1653.0, 288.0, 1680.0, 312.0), // overlapping narrow noise
            line("第一段第三行完整正文文字内容结束。", 895.0, 317.0, 1296.0, 344.0),
            line("第二段第一行完整正文文字内容排满整行", 895.0, 395.0, 1553.0, 422.0),
            line("隐身", 1650.0, 424.0, 1684.0, 441.0), // tiny-gap narrow noise
            line("第二段第二行完整正文文字内容继续。", 895.0, 444.0, 1553.0, 471.0),
        ];

        let stats = compute_column_stats(&lines).expect("stats");
        assert!((stats.median_height - 27.0).abs() < 1e-6);
        assert!((stats.typical_gap - 22.0).abs() < 1e-6, "got {}", stats.typical_gap);
        assert!((stats.col_right - 1553.0).abs() < 1e-6, "got {}", stats.col_right);
    }

    #[test]
    fn chrome_filter_preserves_borderless_editor_top_line_and_left_chapter_opener() {
        let cfg = ClusterConfig::default();

        // 1. Borderless editor where real body text starts right near y=0.
        let editor_lines = vec![
            line("第一行正文紧贴窗口顶部没有应用标题栏干扰", 40.0, 16.0, 760.0, 42.0),
            line("第二行正文以正常行距紧随其后展开叙述", 40.0, 54.0, 760.0, 80.0),
            line("第三行正文继续填满编辑器宽度内容完整", 40.0, 92.0, 760.0, 118.0),
            line("第四行正文结束第一段内容。", 40.0, 130.0, 460.0, 156.0),
            line("第五行开启新一段正文内容继续说明。", 40.0, 186.0, 760.0, 212.0),
        ];
        let editor_page = PageIndex::build(&editor_lines, 900, 700, &cfg);
        assert_eq!(editor_page.left_lines.len(), 5);
        assert_eq!(
            editor_page.left_lines[0].text,
            "第一行正文紧贴窗口顶部没有应用标题栏干扰"
        );

        // 2. Dual-column chapter opener: left page only has a short chapter title,
        //    right page has full body text — left title must NOT be treated as a left sidebar.
        let opener_lines = vec![
            line("第一部分", 80.0, 260.0, 210.0, 296.0),
            line("右栏第一段第一行正文排满整栏宽度内容", 860.0, 200.0, 1500.0, 227.0),
            line("右栏第一段第二行正文排满整栏宽度内容", 860.0, 249.0, 1500.0, 276.0),
            line("右栏第一段第三行正文排满整栏宽度内容", 860.0, 298.0, 1500.0, 325.0),
            line("右栏第一段第四行正文结束。", 860.0, 347.0, 1260.0, 374.0),
        ];
        let opener_filtered = filter_noise_lines(&opener_lines, 1600, 900, &cfg);
        assert!(
            opener_filtered.iter().any(|l| l.text == "第一部分"),
            "chapter opener title on left page must be preserved"
        );

        // 3. Genuine narrow left icon rail beside left-half content IS stripped.
        let left_rail_lines = vec![
            line("目录", 16.0, 180.0, 52.0, 198.0),
            line("笔记", 16.0, 260.0, 52.0, 278.0),
            line("设置", 16.0, 340.0, 52.0, 358.0),
            line("正文第一行从左侧较近位置开始并横跨页面", 140.0, 180.0, 1180.0, 207.0),
            line("正文第二行继续排满阅读区域宽度内容完整", 140.0, 229.0, 1180.0, 256.0),
            line("正文第三行继续排满阅读区域宽度内容完整", 140.0, 278.0, 1180.0, 305.0),
            line("正文第四行结束本段。", 140.0, 327.0, 620.0, 354.0),
        ];
        let rail_page = PageIndex::build(&left_rail_lines, 1300, 800, &cfg);
        assert_eq!(rail_page.left_lines.len(), 4);
        for nav in ["目录", "笔记", "设置"] {
            assert!(rail_page.left_lines.iter().all(|l| l.text != nav));
        }
    }

    #[test]
    fn cross_column_auto_stitch_works_symmetrically_and_respects_boundaries() {
        let cfg = ClusterConfig::default();

        // Reproduce WeRead dual-column broken sentence across left bottom -> right top:
        // Left p2 ends mid-word ("……过分夸大了在小样本中成功复") without terminal punctuation;
        // Right p1 starts flush-left (no indent, same height 24px) with "制实验原始结果的可能性。".
        let lines = vec![
            line("左栏第一段开篇正文内容完整结束。", 128.0, 100.0, 440.0, 124.0),
            line("左栏第二段开始讨论小样本偏差问题", 128.0, 160.0, 540.0, 184.0),
            line("研究过分夸大了在小样本中成功复", 80.0, 194.0, 540.0, 218.0),
            line("制实验原始结果的可能性。后续分析", 660.0, 100.0, 1120.0, 124.0),
            line("进一步验证了该结论的稳健性。", 660.0, 134.0, 960.0, 158.0),
            line("右栏第二段重新首行缩进展开讨论", 708.0, 170.0, 1120.0, 194.0),
            line("新的议题并在此处结束。", 660.0, 204.0, 920.0, 228.0),
        ];

        let page = PageIndex::build(&lines, 1200, 700, &cfg);
        assert!(page.is_dual_column);
        assert!(page.can_stitch_cross_column(&cfg));

        // 1. Clicking left column's last paragraph auto-appends right column's first paragraph
        let left_click = page
            .hit_paragraph_blocks(250.0, 206.0, &cfg, true)
            .expect("hit left last");
        assert_eq!(left_click.len(), 2);
        assert_eq!(left_click[0].0.column, ColumnSide::Left);
        assert!(!left_click[0].1);
        assert_eq!(left_click[1].0.column, ColumnSide::Right);
        assert!(left_click[1].1);
        let merged_left = compose_blocks_text(&[
            left_click[0].0.paragraph_text.as_str(),
            left_click[1].0.paragraph_text.as_str(),
        ]);
        assert!(
            merged_left.contains("过分夸大了在小样本中成功复制实验原始结果的可能性。"),
            "unexpected stitched text: {merged_left}"
        );
        assert!(!merged_left.contains("\n\n"));

        // 2. Symmetric: clicking right column's first paragraph auto-prepends left column's last paragraph
        let right_click = page
            .hit_paragraph_blocks(800.0, 112.0, &cfg, true)
            .expect("hit right first");
        assert_eq!(right_click.len(), 2);
        assert_eq!(right_click[0].0.column, ColumnSide::Left);
        assert!(right_click[0].1);
        assert_eq!(right_click[1].0.column, ColumnSide::Right);
        assert!(!right_click[1].1);
        let merged_right = compose_blocks_text(&[
            right_click[0].0.paragraph_text.as_str(),
            right_click[1].0.paragraph_text.as_str(),
        ]);
        assert_eq!(merged_left, merged_right);

        // 3. Disabling auto_stitch returns only the clicked block
        let no_stitch = page
            .hit_paragraph_blocks(250.0, 206.0, &cfg, false)
            .expect("no stitch");
        assert_eq!(no_stitch.len(), 1);
        assert_eq!(no_stitch[0].0.column, ColumnSide::Left);

        // 4. Negative: left last line ends with terminal punctuation -> must NOT stitch
        let mut terminated = lines.clone();
        terminated[2].text = "研究过分夸大了在小样本中成功复制。".into();
        let page_term = PageIndex::build(&terminated, 1200, 700, &cfg);
        assert!(!page_term.can_stitch_cross_column(&cfg));
        assert_eq!(
            page_term
                .hit_paragraph_blocks(250.0, 206.0, &cfg, true)
                .unwrap()
                .len(),
            1
        );

        // 5. Negative: right first line has first-line indent -> must NOT stitch
        let mut indented_right = lines.clone();
        indented_right[3].bbox.x1 = 708.0; // +48px >= 1.3 * 24px
        let page_indent = PageIndex::build(&indented_right, 1200, 700, &cfg);
        assert!(!page_indent.can_stitch_cross_column(&cfg));

        // 6. Negative: right first line is a larger heading -> must NOT stitch
        let mut heading_right = lines;
        heading_right[3].bbox.y2 = 140.0; // height = 40px vs body 24px
        let page_heading = PageIndex::build(&heading_right, 1200, 700, &cfg);
        assert!(!page_heading.can_stitch_cross_column(&cfg));
    }

    #[test]
    fn merge_same_line_fragments_preserves_and_sorts_ocr_words_with_fallback() {
        let cfg = ClusterConfig::default();
        let frag_right = OcrLine {
            text: "发布新版本。".into(),
            bbox: Rect::new(360.0, 100.0, 504.0, 124.0),
            score: 0.95,
            words: vec![
                OcrWord {
                    text: "发布".into(),
                    bbox: Rect::new(360.0, 100.0, 408.0, 124.0),
                },
                OcrWord {
                    text: "新版本。".into(),
                    bbox: Rect::new(408.0, 100.0, 504.0, 124.0),
                },
            ],
        };
        // Wordless left fragment should synthesize char/word fallback when merged with word-bearing sibling
        let frag_left = OcrLine {
            text: "我们将在".into(),
            bbox: Rect::new(100.0, 100.0, 220.0, 124.0),
            score: 0.95,
            words: Vec::new(),
        };
        let frag_mid = OcrLine {
            text: "2026年".into(),
            bbox: Rect::new(240.0, 100.0, 340.0, 124.0),
            score: 0.95,
            words: vec![
                OcrWord {
                    text: "2026".into(),
                    bbox: Rect::new(240.0, 100.0, 310.0, 124.0),
                },
                OcrWord {
                    text: "年".into(),
                    bbox: Rect::new(310.0, 100.0, 340.0, 124.0),
                },
            ],
        };

        let merged = merge_same_line_fragments(&[frag_right, frag_left, frag_mid], &cfg);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].text, "我们将在2026年发布新版本。");
        assert!(merged[0].words.len() >= 7);
        // Verify strictly non-decreasing x1 order across all merged words
        for pair in merged[0].words.windows(2) {
            assert!(pair[0].bbox.x1 <= pair[1].bbox.x1);
        }
        assert_eq!(merged[0].words.first().unwrap().text, "我");
        assert_eq!(merged[0].words.last().unwrap().text, "新版本。");
    }

    #[test]
    fn hit_span_supports_single_line_multiline_and_cross_column_with_block_context() {
        let cfg = ClusterConfig::default();

        // Construct dual-column page with 10 chars per 400px line (40px per char) for exact geometry
        // Left col x=[80..480], Right col x=[680..1080]
        let lines = vec![
            line("左栏首段共有十个汉字", 80.0, 100.0, 480.0, 124.0), // 40px/char
            line("第二行用来测试跨行划", 80.0, 134.0, 480.0, 158.0),
            line("选以及自动获取整段。", 80.0, 168.0, 480.0, 192.0),
            line("左栏末段谈小样本中复", 80.0, 240.0, 480.0, 264.0),
            line("制原始实验结果之可能", 680.0, 100.0, 1080.0, 124.0),
            line("性以及其统计学含义。", 680.0, 134.0, 1080.0, 158.0),
            line("右栏次段另起一段讨论", 720.0, 200.0, 1080.0, 224.0),
            line("其余话题并就此结束。", 680.0, 234.0, 1080.0, 258.0),
        ];

        let page = PageIndex::build(&lines, 1200, 700, &cfg);
        assert!(page.is_dual_column);
        assert!(page.can_stitch_cross_column(&cfg));

        // 1. Single-line drag: line 0 chars [2..6] -> "首段共有" (x: 160..320), also test reverse drag
        let single_ltr = page
            .hit_span(165.0, 112.0, 315.0, 112.0, &cfg, true)
            .expect("single line span");
        assert_eq!(single_ltr.focus_text, "首段共有");
        assert_eq!(single_ltr.focus_rects.len(), 1);
        assert_eq!(single_ltr.blocks.len(), 1);
        assert_eq!(single_ltr.blocks[0].0.line_range, (0, 2));
        assert!(single_ltr.blocks[0].0.paragraph_text.contains("自动获取整段。"));

        let single_rtl = page
            .hit_span(315.0, 112.0, 165.0, 112.0, &cfg, true)
            .expect("reverse single line span");
        assert_eq!(single_rtl.focus_text, "首段共有");

        // 2. Same-column multi-line drag: from line 1 "测试跨行划" (x=280) to line 2 "选以及" (x=200)
        let multi = page
            .hit_span(285.0, 146.0, 195.0, 180.0, &cfg, true)
            .expect("multiline span");
        assert_eq!(multi.focus_text, "测试跨行划选以及");
        assert_eq!(multi.focus_rects.len(), 2);
        assert_eq!(multi.blocks.len(), 1);
        assert_eq!(multi.blocks[0].0.line_range, (0, 2));

        // 3. Cross-column drag: from left bottom "小样本中复" (x=280, y=252) to right top "制原始实验" (x=880, y=112)
        let cross = page
            .hit_span(285.0, 252.0, 875.0, 112.0, &cfg, true)
            .expect("cross-column span");
        assert_eq!(cross.focus_text, "小样本中复制原始实验");
        assert_eq!(cross.focus_rects.len(), 2);
        assert_eq!(cross.blocks.len(), 2);
        assert_eq!(cross.blocks[0].0.column, ColumnSide::Left);
        assert_eq!(cross.blocks[1].0.column, ColumnSide::Right);
        let full_ctx = compose_blocks_text(&[
            cross.blocks[0].0.paragraph_text.as_str(),
            cross.blocks[1].0.paragraph_text.as_str(),
        ]);
        assert!(full_ctx.contains("小样本中复制原始实验结果之可能性以及其统计学含义。"));

        // 4. Drag only inside left bottom line with auto_stitch=true -> block_context automatically pulls right first paragraph
        let single_side_stitched = page
            .hit_span(285.0, 252.0, 475.0, 252.0, &cfg, true)
            .expect("left side stitched span");
        assert_eq!(single_side_stitched.focus_text, "小样本中复");
        assert_eq!(single_side_stitched.blocks.len(), 2);
        assert!(single_side_stitched.blocks[1].1);

        // 5. Lookup focus rects for Popover inline selection across lines
        let rects = page.find_focus_rects_in_blocks(&[(ColumnSide::Left, (0, 2))], "跨行划选以及");
        assert_eq!(rects.len(), 2);
    }
}
