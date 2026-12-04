pub mod rapid_ocr;
pub mod win_ocr;

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Axis-aligned rectangle in physical image coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl Rect {
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self { x1, y1, x2, y2 }
    }

    pub fn from_xywh(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self {
            x1: x,
            y1: y,
            x2: x + w,
            y2: y + h,
        }
    }

    pub fn width(&self) -> f64 {
        (self.x2 - self.x1).max(0.0)
    }

    pub fn height(&self) -> f64 {
        (self.y2 - self.y1).max(0.0)
    }

    pub fn center_x(&self) -> f64 {
        (self.x1 + self.x2) * 0.5
    }

    pub fn center_y(&self) -> f64 {
        (self.y1 + self.y2) * 0.5
    }

    pub fn is_valid(&self) -> bool {
        self.x1.is_finite()
            && self.y1.is_finite()
            && self.x2.is_finite()
            && self.y2.is_finite()
            && self.x2 > self.x1
            && self.y2 > self.y1
    }

    pub fn contains_point(&self, x: f64, y: f64, padding: f64) -> bool {
        x >= self.x1 - padding
            && x <= self.x2 + padding
            && y >= self.y1 - padding
            && y <= self.y2 + padding
    }

    pub fn union(&self, other: &Rect) -> Rect {
        Rect {
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
            x2: self.x2.max(other.x2),
            y2: self.y2.max(other.y2),
        }
    }

    pub fn offset(&self, dx: f64, dy: f64) -> Rect {
        Rect {
            x1: self.x1 + dx,
            y1: self.y1 + dy,
            x2: self.x2 + dx,
            y2: self.y2 + dy,
        }
    }

    pub fn scale(&self, sx: f64, sy: f64) -> Rect {
        Rect {
            x1: self.x1 * sx,
            y1: self.y1 * sy,
            x2: self.x2 * sx,
            y2: self.y2 * sy,
        }
    }

    /// Vertical overlap ratio: `overlap_y / min(h1, h2)`.
    pub fn vertical_overlap_ratio(&self, other: &Rect) -> f64 {
        let min_h = self.height().min(other.height());
        if min_h <= 0.0 {
            return 0.0;
        }
        let overlap = (self.y2.min(other.y2) - self.y1.max(other.y1)).max(0.0);
        overlap / min_h
    }
}

/// A single line or text fragment recognized by an OCR backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub bbox: Rect,
    pub score: f32,
}

/// Raw BGRA8 frame captured from the target window.
#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    /// Tightly packed BGRA8 pixels (`width * height * 4` bytes).
    pub bgra: Vec<u8>,
}

impl CapturedImage {
    pub fn new_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Result<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| anyhow::anyhow!("image dimensions overflow"))?;
        anyhow::ensure!(
            bgra.len() == expected,
            "BGRA buffer length mismatch: got {}, expected {} ({}x{})",
            bgra.len(),
            expected,
            width,
            height
        );
        Ok(Self {
            width,
            height,
            bgra,
        })
    }

    /// Crop a sub-rectangle clamped to image bounds.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Result<Self> {
        let x0 = x.min(self.width);
        let y0 = y.min(self.height);
        let cw = w.min(self.width.saturating_sub(x0));
        let ch = h.min(self.height.saturating_sub(y0));
        anyhow::ensure!(cw > 0 && ch > 0, "crop region is empty");

        let mut out = Vec::with_capacity((cw as usize) * (ch as usize) * 4);
        let src_stride = (self.width as usize) * 4;
        let row_bytes = (cw as usize) * 4;
        for row in y0..(y0 + ch) {
            let start = (row as usize) * src_stride + (x0 as usize) * 4;
            out.extend_from_slice(&self.bgra[start..start + row_bytes]);
        }
        Self::new_bgra(cw, ch, out)
    }

    /// Downscale image proportionally if either side exceeds `max_dim`.
    /// Returns `(scaled_image, scale_x_to_original, scale_y_to_original)`.
    pub fn downscale_if_needed(&self, max_dim: u32) -> (Self, f64, f64) {
        if self.width <= max_dim && self.height <= max_dim {
            return (self.clone(), 1.0, 1.0);
        }
        let max_side = self.width.max(self.height) as f64;
        let ratio = (max_dim as f64) / max_side;
        let dst_w = ((self.width as f64 * ratio).floor() as u32).max(1);
        let dst_h = ((self.height as f64 * ratio).floor() as u32).max(1);

        let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
        let sx = self.width as f64 / dst_w as f64;
        let sy = self.height as f64 / dst_h as f64;

        for dy in 0..dst_h {
            let fy = ((dy as f64 + 0.5) * sy - 0.5).clamp(0.0, (self.height - 1) as f64);
            let y0 = fy.floor() as u32;
            let y1 = (y0 + 1).min(self.height - 1);
            let wy = fy - y0 as f64;

            for dx in 0..dst_w {
                let fx = ((dx as f64 + 0.5) * sx - 0.5).clamp(0.0, (self.width - 1) as f64);
                let x0 = fx.floor() as u32;
                let x1 = (x0 + 1).min(self.width - 1);
                let wx = fx - x0 as f64;

                let i00 = ((y0 * self.width + x0) * 4) as usize;
                let i10 = ((y0 * self.width + x1) * 4) as usize;
                let i01 = ((y1 * self.width + x0) * 4) as usize;
                let i11 = ((y1 * self.width + x1) * 4) as usize;
                let dst = ((dy * dst_w + dx) * 4) as usize;

                for c in 0..4 {
                    let top = self.bgra[i00 + c] as f64 * (1.0 - wx)
                        + self.bgra[i10 + c] as f64 * wx;
                    let bot = self.bgra[i01 + c] as f64 * (1.0 - wx)
                        + self.bgra[i11 + c] as f64 * wx;
                    out[dst + c] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }

        let scaled = Self {
            width: dst_w,
            height: dst_h,
            bgra: out,
        };
        (scaled, sx, sy)
    }
}

/// Unified OCR engine interface allowing seamless switching between
/// `Windows.Media.Ocr` (zero-dependency) and RapidOCR ONNX (PP-OCRv4).
pub trait OcrEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn recognize(&self, image: &CapturedImage) -> Result<Vec<OcrLine>>;
}

/// Join adjacent OCR word/line tokens cleanly:
/// - No artificial spaces between CJK characters (fixes `Windows.Media.Ocr` CJK spacing)
/// - Preserves single spaces between adjacent Latin/ASCII words and after ASCII punctuation
pub fn join_ocr_tokens<S: AsRef<str>>(tokens: &[S]) -> String {
    let mut out = String::new();
    for raw in tokens {
        let token = raw.as_ref().trim();
        if token.is_empty() {
            continue;
        }
        if let (Some(prev), Some(next)) = (out.chars().last(), token.chars().next()) {
            let needs_space = (prev.is_ascii_alphanumeric() && next.is_ascii_alphanumeric())
                || (matches!(prev, ',' | ';' | ':' | '?' | '!' | ')')
                    && next.is_ascii_alphanumeric());
            if needs_space {
                out.push(' ');
            }
        }
        out.push_str(token);
    }
    out
}

/// Create the best available local OCR engine.
/// Prefers RapidOCR if configured with local ONNX models; otherwise falls back to `Windows.Media.Ocr`.
pub fn create_default_ocr_engine() -> Result<Box<dyn OcrEngine>> {
    if let Some(rapid) = rapid_ocr::RapidOcrEngine::try_from_default_models() {
        return Ok(Box::new(rapid));
    }
    let win = win_ocr::WinOcrEngine::new_default()?;
    Ok(Box::new(win))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_tokens_collapses_cjk_spaces_and_preserves_english() {
        assert_eq!(
            join_ocr_tokens(&["这", "是", "一", "段", "中", "文", "。"]),
            "这是一段中文。"
        );
        assert_eq!(
            join_ocr_tokens(&["Hello", "world,", "from", "Tauri", "2"]),
            "Hello world, from Tauri 2"
        );
        assert_eq!(
            join_ocr_tokens(&["使用", "Tauri", "2", "构建", "桌面", "工具"]),
            "使用Tauri 2构建桌面工具"
        );
    }

    #[test]
    fn downscale_respects_max_dim_and_reports_scale() {
        let img = CapturedImage::new_bgra(200, 100, vec![128; 200 * 100 * 4]).unwrap();
        let (scaled, sx, sy) = img.downscale_if_needed(100);
        assert_eq!(scaled.width, 100);
        assert_eq!(scaled.height, 50);
        assert!((sx - 2.0).abs() < 1e-6);
        assert!((sy - 2.0).abs() < 1e-6);
    }
}
