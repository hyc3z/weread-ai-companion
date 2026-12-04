use serde::{Deserialize, Serialize};

use crate::ocr::{join_ocr_tokens, OcrLine, Rect};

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
}

impl Default for ClusterConfig {
    fn default() -> Self {
        Self {
            min_score: 0.35,
            gutter_min_ratio: 0.35,
            gutter_max_ratio: 0.65,
            min_gutter_width_ratio: 0.03,
            same_line_overlap_ratio: 0.60,
            hit_vertical_tolerance_mult: 1.20,
            gap_jump_mult: 1.55,
            gap_height_mult: 0.55,
            font_size_jump_mult: 0.35,
            first_line_indent_mult: 1.30,
            short_line_right_margin_mult: 2.20,
            filter_floating_buttons: true,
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

        let page_context = build_page_context(
            &left_lines,
            left_stats.as_ref(),
            &right_lines,
            right_stats.as_ref(),
            config,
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

/// Filter empty, invalid, low-confidence, or floating-action-button OCR noise.
pub fn filter_noise_lines(
    raw_lines: &[OcrLine],
    image_width: u32,
    image_height: u32,
    config: &ClusterConfig,
) -> Vec<OcrLine> {
    let w = image_width as f64;
    let h = image_height as f64;
    raw_lines
        .iter()
        .filter(|line| {
            let trimmed = line.text.trim();
            if trimmed.is_empty() || !line.bbox.is_valid() {
                return false;
            }
            if line.score < config.min_score {
                return false;
            }
            if config.filter_floating_buttons && w > 0.0 && h > 0.0 {
                let char_count = trimmed.chars().count();
                let in_bottom_right = line.bbox.x1 > 0.84 * w && line.bbox.y1 > 0.74 * h;
                let very_narrow = line.bbox.width() < 0.075 * w;
                if in_bottom_right && very_narrow && char_count <= 2 {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect()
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
/// Fragments are merged when `overlap_y / min(h1, h2) > 0.6` and sorted left-to-right.
pub fn merge_same_line_fragments(lines: &[OcrLine], config: &ClusterConfig) -> Vec<OcrLine> {
    if lines.is_empty() {
        return Vec::new();
    }

    let mut sorted = lines.to_vec();
    sorted.sort_by(|a, b| {
        a.bbox
            .center_y()
            .total_cmp(&b.bbox.center_y())
            .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
    });

    let mut groups: Vec<Vec<OcrLine>> = Vec::new();

    for line in sorted {
        let mut matched_group: Option<usize> = None;
        let mut best_overlap = 0.0_f64;

        for (idx, group) in groups.iter().enumerate() {
            // Compare against the group's vertical envelope.
            let group_rect = group
                .iter()
                .skip(1)
                .fold(group[0].bbox, |acc, item| acc.union(&item.bbox));
            let overlap = group_rect.vertical_overlap_ratio(&line.bbox);
            if overlap > config.same_line_overlap_ratio && overlap > best_overlap {
                best_overlap = overlap;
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
            OcrLine { text, bbox, score }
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
pub fn compute_column_stats(lines: &[OcrLine]) -> Option<ColumnStats> {
    if lines.is_empty() {
        return None;
    }

    let mut heights: Vec<f64> = lines.iter().map(|l| l.bbox.height()).collect();
    let median_height = percentile(&mut heights, 0.50).max(1.0);

    let mut x1s: Vec<f64> = lines.iter().map(|l| l.bbox.x1).collect();
    let mut x2s: Vec<f64> = lines.iter().map(|l| l.bbox.x2).collect();
    let col_left = percentile(&mut x1s, 0.10);
    let col_right = percentile(&mut x2s, 0.90);

    let all_gaps: Vec<f64> = lines
        .windows(2)
        .map(|w| (w[1].bbox.y1 - w[0].bbox.y2).max(0.0))
        .collect();

    // Exclude obvious large paragraph/section gaps before computing the regular line gap.
    // If every gap exceeds 2 * median_height (e.g. isolated single-line headings/paragraphs),
    // fall back to standard leading (0.35 * median_height) so those gaps still trigger splits.
    let mut regular_gaps: Vec<f64> = all_gaps
        .iter()
        .copied()
        .filter(|&g| g <= 2.0 * median_height)
        .collect();

    let typical_gap = if !regular_gaps.is_empty() {
        percentile(&mut regular_gaps, 0.25)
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
) -> String {
    let mut paragraphs = Vec::new();
    if let Some(stats) = left_stats {
        paragraphs.extend(column_to_paragraphs(left_lines, stats, config));
    }
    if let Some(stats) = right_stats {
        paragraphs.extend(column_to_paragraphs(right_lines, stats, config));
    }
    paragraphs.join("\n\n")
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
}
